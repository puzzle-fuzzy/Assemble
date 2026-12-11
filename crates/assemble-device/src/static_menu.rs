//! Windows 文件夹的静态服务入口。
//!
//! 入口登记在目录类型上，因此父目录和任意层级的子目录都有相同的菜单；文件夹空白处
//! 另有一个入口。它们都只把用户选择的一个根目录交给 Rust，不从网页接收本机路径。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// 后面必须恰好跟一个文件夹路径；文件系统核验由服务管理器负责。
pub const SERVE_FOLDER_FLAG: &str = "--serve-folder";

/// 选中文件夹时的入口，不给普通文件或磁盘类型登记。
pub const FOLDER_MENU_KEY: &str = r"Software\Classes\Directory\shell\AssembleServe";

/// 在当前文件夹空白处点击右键时的入口。
pub const BACKGROUND_MENU_KEY: &str = r"Software\Classes\Directory\Background\shell\AssembleServe";

/// 右键菜单上的文字。
pub const MENU_LABEL: &str = "用 Assemble 开启静态服务";

/// 从首次启动或单实例转交的参数中读取一个文件夹。
///
/// 缺少路径、多路径、重复选项和混入文件发送操作均拒绝，不能只取第一项后意外共享。
/// 相对路径按本次启动的工作目录补全，不在这里访问文件系统。
pub fn folder_to_serve<I, S>(arguments: I, cwd: &Path) -> Option<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let arguments: Vec<S> = arguments.into_iter().collect();
    if arguments
        .iter()
        .any(|argument| argument.as_ref() == crate::send_menu::SEND_FLAG)
    {
        return None;
    }
    let mut positions = arguments
        .iter()
        .enumerate()
        .filter(|(_, argument)| argument.as_ref() == SERVE_FOLDER_FLAG)
        .map(|(index, _)| index);
    let position = positions.next()?;
    if positions.next().is_some() {
        return None;
    }
    let [argument] = &arguments[position + 1..] else {
        return None;
    };
    let argument = argument.as_ref();
    if argument.is_empty() || argument.to_string_lossy().starts_with("--") {
        return None;
    }
    let folder = PathBuf::from(argument);
    Some(if folder.is_absolute() {
        folder
    } else {
        cwd.join(folder)
    })
}

/// `%1` 是选中的目录，`%V` 是空白处所在目录。
///
/// 目录末尾补 `\.`，避免 `%V` 为 `C:\` 时，最后的反斜杠把 Windows 命令行的闭引号
/// 转义。这个等价目录由后续规范化处理，应用路径和目录路径始终分别加引号。
pub fn menu_command(application: &Path, background: bool) -> String {
    let selected = if background { "%V" } else { "%1" };
    format!(
        "\"{}\" {SERVE_FOLDER_FLAG} \"{selected}\\.\"",
        application.display()
    )
}

/// 只在 Windows 正式运行时由应用壳调用，和发送菜单共用设置开关。
#[cfg(windows)]
pub mod registry {
    use std::io;
    use std::path::Path;

    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    use super::{BACKGROUND_MENU_KEY, FOLDER_MENU_KEY, MENU_LABEL, menu_command};

    const MENUS: [(&str, bool); 2] = [(FOLDER_MENU_KEY, false), (BACKGROUND_MENU_KEY, true)];

    /// 两个菜单是否都完整指向当前应用。
    pub fn points_to(application: &Path) -> bool {
        points_to_in(&RegKey::predef(HKEY_CURRENT_USER), application)
    }

    fn points_to_in(root: &RegKey, application: &Path) -> bool {
        MENUS.iter().all(|(path, background)| {
            let Ok(menu) = root.open_subkey(path) else {
                return false;
            };
            let Ok(command) = menu.open_subkey("command") else {
                return false;
            };
            menu.get_value::<String, _>("")
                .is_ok_and(|value| value == MENU_LABEL)
                && menu
                    .get_value::<String, _>("Icon")
                    .is_ok_and(|value| value == application.to_string_lossy().as_ref())
                && command
                    .get_value::<String, _>("")
                    .is_ok_and(|value| value == menu_command(application, *background))
        })
    }

    /// 登记目录及目录背景菜单；启动时也会修复旧安装路径或缺失的其中一项。
    pub fn install(application: &Path) -> io::Result<()> {
        install_in(&RegKey::predef(HKEY_CURRENT_USER), application)
    }

    fn install_in(root: &RegKey, application: &Path) -> io::Result<()> {
        if points_to_in(root, application) {
            return Ok(());
        }
        for (path, background) in MENUS {
            let (menu, _) = root.create_subkey(path)?;
            menu.set_value("", &MENU_LABEL)?;
            menu.set_value("Icon", &application.to_string_lossy().to_string())?;
            let (command, _) = menu.create_subkey("command")?;
            command.set_value("", &menu_command(application, background))?;
        }
        Ok(())
    }

    /// 仅移除自己的两项；即使其中一项失败，也尝试移除另一项。
    pub fn remove() -> io::Result<()> {
        remove_from(&RegKey::predef(HKEY_CURRENT_USER))
    }

    fn remove_from(root: &RegKey) -> io::Result<()> {
        let mut failure = None;
        for (path, _) in MENUS {
            if let Err(error) = root.delete_subkey_all(path)
                && error.kind() != io::ErrorKind::NotFound
                && failure.is_none()
            {
                failure = Some(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn directory_and_background_registration_repairs_and_removes_only_own_menus() {
            let temporary = tempfile::tempdir().unwrap();
            let test_key = format!(
                "Software\\Assemble\\Tests\\{}",
                temporary.path().file_name().unwrap().to_str().unwrap()
            );
            let user = RegKey::predef(HKEY_CURRENT_USER);
            let (root, _) = user.create_subkey(&test_key).unwrap();
            let (other, _) = root
                .create_subkey(r"Software\Classes\Directory\shell\AnotherApplication")
                .unwrap();
            other.set_value("", &"保留目录菜单").unwrap();
            let application = Path::new(r"C:\Program Files\Assemble\assemble-desktop.exe");

            install_in(&root, application).unwrap();
            assert!(points_to_in(&root, application));
            for (path, background) in MENUS {
                let menu = root.open_subkey(path).unwrap();
                assert_eq!(menu.get_value::<String, _>("").unwrap(), MENU_LABEL);
                let command = menu.open_subkey("command").unwrap();
                assert_eq!(
                    command.get_value::<String, _>("").unwrap(),
                    menu_command(application, background)
                );
            }
            assert!(
                root.open_subkey(r"Software\Classes\*\shell\AssembleServe")
                    .is_err()
            );
            root.delete_subkey_all(BACKGROUND_MENU_KEY).unwrap();
            assert!(!points_to_in(&root, application));
            install_in(&root, application).unwrap();
            assert!(points_to_in(&root, application));

            let moved = Path::new(r"D:\新路径\Assemble.exe");
            install_in(&root, moved).unwrap();
            assert!(!points_to_in(&root, application));
            assert!(points_to_in(&root, moved));
            remove_from(&root).unwrap();
            assert!(!points_to_in(&root, moved));
            remove_from(&root).unwrap();
            assert_eq!(other.get_value::<String, _>("").unwrap(), "保留目录菜单");

            drop(other);
            drop(root);
            user.delete_subkey_all(test_key).unwrap();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    fn cwd() -> PathBuf {
        PathBuf::from(if cfg!(windows) {
            r"C:\本机资料"
        } else {
            "/本机资料"
        })
    }

    #[test]
    fn startup_and_forwarded_requests_resolve_the_selected_directory() {
        let root = cwd().join("网站 空格");
        let child = root.join("子文件夹");
        for folder in [&root, &child] {
            let arguments = [
                OsString::from("assemble.exe"),
                OsString::from(SERVE_FOLDER_FLAG),
                folder.as_os_str().to_owned(),
            ];
            assert_eq!(folder_to_serve(&arguments, &cwd()), Some(folder.clone()));
        }
        assert_eq!(
            folder_to_serve([SERVE_FOLDER_FLAG, "子文件夹"], &root),
            Some(child)
        );
    }

    #[test]
    fn absent_missing_multiple_or_mixed_requests_never_choose_a_folder() {
        for arguments in [
            vec![],
            vec!["assemble.exe"],
            vec!["--background"],
            vec![SERVE_FOLDER_FLAG],
            vec![SERVE_FOLDER_FLAG, ""],
            vec![SERVE_FOLDER_FLAG, "--background"],
            vec![SERVE_FOLDER_FLAG, "one", "two"],
            vec![SERVE_FOLDER_FLAG, "one", SERVE_FOLDER_FLAG, "two"],
            vec![SERVE_FOLDER_FLAG, "one", "--background"],
            vec!["--send", "file.txt", SERVE_FOLDER_FLAG, "one"],
        ] {
            assert_eq!(folder_to_serve(arguments, &cwd()), None);
        }
        assert_eq!(
            folder_to_serve([SERVE_FOLDER_FLAG, "./--folder"], &cwd()),
            Some(cwd().join("./--folder"))
        );
    }

    #[test]
    fn menus_apply_to_all_directory_depths_and_quote_both_arguments() {
        assert_eq!(
            FOLDER_MENU_KEY,
            r"Software\Classes\Directory\shell\AssembleServe"
        );
        assert_eq!(
            BACKGROUND_MENU_KEY,
            r"Software\Classes\Directory\Background\shell\AssembleServe"
        );
        assert!(!FOLDER_MENU_KEY.contains(r"\*\"));
        let application = cwd().join("Program Files").join("Assemble.exe");
        assert_eq!(
            menu_command(&application, false),
            format!("\"{}\" --serve-folder \"%1\\.\"", application.display())
        );
        assert_eq!(
            menu_command(&application, true),
            format!("\"{}\" --serve-folder \"%V\\.\"", application.display())
        );
        assert_eq!(MENU_LABEL, "用 Assemble 开启静态服务");
    }

    #[cfg(windows)]
    #[test]
    fn a_drive_root_with_the_command_suffix_stays_absolute() {
        assert_eq!(
            folder_to_serve([SERVE_FOLDER_FLAG, r"C:\\."], &cwd()),
            Some(PathBuf::from(r"C:\\."))
        );
    }
}
