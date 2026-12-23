mod app;
mod capture;
mod geometry;
mod hotkey;
mod overlay;
mod selection;

use std::{fs::File, io::Write, path::Path, process::ExitCode};

struct Screenshot {
    png: Vec<u8>,
    width: usize,
    height: usize,
}

fn conflict(path: &Path) -> String {
    format!("{} 已存在，请先移动或重命名该文件", path.display())
}

fn check_dimensions(expected: (usize, usize), actual: (usize, usize)) -> Result<(), String> {
    if expected.0 == 0 || expected.1 == 0 {
        return Err("主显示器像素尺寸无效".into());
    }
    if actual != expected {
        return Err(format!(
            "截图尺寸不符，期望 {}×{}，实际 {}×{}",
            expected.0, expected.1, actual.0, actual.1
        ));
    }
    Ok(())
}

fn run() -> Result<(), String> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--app")) {
        return app::run();
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("screenshot.png");
    if path
        .try_exists()
        .map_err(|err| format!("无法检查 {}：{err}", path.display()))?
    {
        return Err(conflict(&path));
    }
    let shot = objc2::rc::autoreleasepool(|_| {
        let image = capture::main_display()?;
        capture::encode(&image)
    })?;
    save(&shot, &path)
}

fn save(shot: &Screenshot, path: &Path) -> Result<(), String> {
    let mut file = File::create_new(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            conflict(path)
        } else {
            format!("无法创建 {}：{err}", path.display())
        }
    })?;
    file.write_all(&shot.png)
        .map_err(|err| format!("写入 {} 失败，文件可能不完整：{err}", path.display()))?;
    println!(
        "{}（宽 {} 像素，高 {} 像素）",
        path.display(),
        shot.width,
        shot.height
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("RustSnap：{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Screenshot, check_dimensions, save};

    #[test]
    fn save_refuses_to_replace_an_existing_file() {
        let path =
            std::env::temp_dir().join(format!("rust-snap-{}-selection.png", std::process::id()));
        let mut shot = Screenshot {
            png: vec![1, 2, 3],
            width: 1,
            height: 1,
        };
        save(&shot, &path).unwrap();
        shot.png = vec![4, 5];
        let result = save(&shot, &path);
        let contents = std::fs::read(&path).unwrap();
        std::fs::remove_file(path).unwrap();
        assert!(result.unwrap_err().contains("已存在"));
        assert_eq!(contents, [1, 2, 3]);
    }

    #[test]
    fn accepts_full_pixel_size() {
        assert!(check_dimensions((3840, 2160), (3840, 2160)).is_ok());
    }

    #[test]
    fn rejects_logical_size_and_wrong_height() {
        assert!(check_dimensions((3840, 2160), (1920, 1080)).is_err());
        assert!(check_dimensions((3840, 2160), (3840, 1080)).is_err());
    }

    #[test]
    fn rejects_empty_mode() {
        assert!(check_dimensions((0, 2160), (0, 2160)).is_err());
    }
}
