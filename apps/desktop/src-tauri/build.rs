// 构建时读取服务端地址。环境变量变了就重新编译，不用手动清理。
fn main() {
    println!("cargo::rerun-if-env-changed=ASSEMBLE_SERVER_ORIGIN");
    println!("cargo::rerun-if-changed=icons/development/icon.ico");
    let attributes = tauri_build::Attributes::new();
    #[cfg(target_os = "windows")]
    let attributes = if std::env::var("PROFILE").as_deref() == Ok("debug") {
        attributes.windows_attributes(
            tauri_build::WindowsAttributes::new().window_icon_path("icons/development/icon.ico"),
        )
    } else {
        attributes
    };
    tauri_build::try_build(attributes).expect("desktop build configuration must be valid");
}
