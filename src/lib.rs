pub mod app;
pub mod default_app;
pub mod errors;
pub mod pdf;
pub mod recent;
pub mod scanner;

use std::path::PathBuf;

/// Resolve `pdfium.dll`:
/// 1. `PDFIUM_LIB_PATH` env var (file path, or directory containing the dll),
/// 2. beside the executable (release bundle layout),
/// 3. `vendor/pdfium/lib/pdfium.dll` relative to the exe (workspace layout),
/// 4. `vendor/pdfium/lib/pdfium.dll` relative to the working directory.
pub fn pdfium_path() -> PathBuf {
    if let Ok(env_path) = std::env::var("PDFIUM_LIB_PATH") {
        let p = PathBuf::from(&env_path);
        if p.extension().map(|e| e == "dll").unwrap_or(false) {
            return p;
        }
        return p.join("pdfium.dll");
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default();
    let beside_exe = exe_dir.join("pdfium.dll");
    if beside_exe.exists() {
        return beside_exe;
    }
    let vendored = exe_dir.join("vendor/pdfium/lib/pdfium.dll");
    if vendored.exists() {
        return vendored;
    }
    let cwd_vendored = PathBuf::from("vendor/pdfium/lib/pdfium.dll");
    if cwd_vendored.exists() {
        return cwd_vendored;
    }
    exe_dir.join("../../vendor/pdfium/lib/pdfium.dll")
}
