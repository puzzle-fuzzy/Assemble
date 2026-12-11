//! 环境颜色编进程序，不能被网页、账户或服务地址切换。

#[cfg(debug_assertions)]
const WINDOW: &[u8] = include_bytes!("../icons/development/icon.png");
#[cfg(not(debug_assertions))]
const WINDOW: &[u8] = include_bytes!("../icons/icon.png");
#[cfg(debug_assertions)]
const TRAY: &[u8] = include_bytes!("../icons/development/tray-icon.png");
#[cfg(not(debug_assertions))]
const TRAY: &[u8] = include_bytes!("../icons/tray-icon.png");

pub fn window() -> tauri::image::Image<'static> {
    tauri::image::Image::from_bytes(WINDOW).expect("bundled window icon must be a valid PNG")
}

pub fn tray() -> tauri::Result<tauri::image::Image<'static>> {
    tauri::image::Image::from_bytes(TRAY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_icons_use_the_build_environment_color_and_transparency() {
        let expected = if cfg!(debug_assertions) {
            [239, 68, 68]
        } else {
            [255, 255, 255]
        };
        for image in [window(), tray().unwrap()] {
            let pixels = image.rgba().as_chunks::<4>().0;
            assert!(pixels.iter().any(|pixel| pixel[3] == 0));
            assert!(pixels.iter().any(|pixel| pixel[3] == 255));
            assert!(
                pixels
                    .iter()
                    .filter(|pixel| pixel[3] == 255)
                    .all(|pixel| pixel[..3] == expected)
            );
        }
    }
}
