use std::process::ExitCode;

fn main() -> ExitCode {
    let result = if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--app")) {
        rust_snap::run_app()
    } else {
        rust_snap::run_cli()
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("RustSnap：{message}");
            ExitCode::FAILURE
        }
    }
}
