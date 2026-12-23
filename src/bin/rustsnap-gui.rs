use std::process::ExitCode;

fn main() -> ExitCode {
    match rust_snap::run_app() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("RustSnap：{message}");
            ExitCode::FAILURE
        }
    }
}
