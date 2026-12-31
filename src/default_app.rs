//! Registers RzPdfEditor as a handler for `.pdf` files (per-user file
//! association) and opens the official Windows "how do you want to open
//! this file type" confirmation UI. Modern Windows protects the
//! UserChoice hash, so a default cannot be silently forced — the user
//! confirms in the system dialog, which also lists the app in
//! Settings → Default apps.

use std::path::Path;

use crate::errors::UserError;

pub const PROGID: &str = "RzPdfEditor.PDF";
pub const APP_NAME: &str = "RzPdfEditor";

pub fn open_command_for(exe: &Path) -> String {
    format!("\"{}\" \"%1\"", exe.display())
}

#[cfg(windows)]
fn set_string_value(
    root: windows::Win32::System::Registry::HKEY,
    subkey: &str,
    name: Option<&str>,
    value: &str,
) -> Result<(), UserError> {
    use windows::Win32::System::Registry::{
        HKEY, REG_SZ, RegCloseKey, RegCreateKeyW, RegSetValueExW,
    };
    let subkey_wide: Vec<u16> = subkey.encode_utf16().chain([0]).collect();
    let mut hkey = HKEY::default();
    let err = unsafe {
        RegCreateKeyW(
            root,
            windows::core::PCWSTR(subkey_wide.as_ptr()),
            &mut hkey,
        )
    };
    if err.0 != 0 {
        return Err(UserError::io(format!(
            "create registry key {subkey} (error {})",
            err.0
        )));
    }
    let value_wide: Vec<u16> = value.encode_utf16().collect();
    let name_wide: Vec<u16> = name
        .map(|n| n.encode_utf16().chain([0]).collect())
        .unwrap_or_default();
    let name_ptr = if name.is_some() {
        windows::core::PCWSTR(name_wide.as_ptr())
    } else {
        windows::core::PCWSTR::null()
    };
    let value_bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(value_wide.as_ptr() as *const u8, value_wide.len() * 2)
    };
    let err = unsafe { RegSetValueExW(hkey, name_ptr, 0, REG_SZ, Some(value_bytes)) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if err.0 != 0 {
        return Err(UserError::io(format!(
            "write registry {subkey}\\{} (error {})",
            name.unwrap_or("(default)"),
            err.0
        )));
    }
    Ok(())
}

/// Write the per-user (HKCU) file-association and capabilities keys.
#[cfg(windows)]
pub fn register_pdf_handler(exe: &Path) -> Result<(), UserError> {
    use windows::Win32::System::Registry::HKEY_CURRENT_USER;

    let exe_str = exe.display().to_string();
    let exe_file = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| UserError::io("executable path has no file name"))?;
    let classes = "Software\\Classes";

    set_string_value(
        HKEY_CURRENT_USER,
        &format!("{classes}\\{PROGID}"),
        None,
        "RzPdf Editor PDF Document",
    )?;
    set_string_value(
        HKEY_CURRENT_USER,
        &format!("{classes}\\{PROGID}\\DefaultIcon"),
        None,
        &format!("{exe_str},0"),
    )?;
    set_string_value(
        HKEY_CURRENT_USER,
        &format!("{classes}\\{PROGID}\\shell\\open\\command"),
        None,
        &open_command_for(exe),
    )?;
    set_string_value(HKEY_CURRENT_USER, &format!("{classes}\\.pdf"), None, PROGID)?;
    set_string_value(
        HKEY_CURRENT_USER,
        &format!("{classes}\\Applications\\{exe_file}\\Capabilities\\FileAssociations"),
        Some(".pdf"),
        PROGID,
    )?;
    set_string_value(
        HKEY_CURRENT_USER,
        &format!("{classes}\\Applications\\{exe_file}\\SupportedTypes"),
        Some(".pdf"),
        "",
    )?;
    set_string_value(
        HKEY_CURRENT_USER,
        "Software\\RegisteredApplications",
        Some(APP_NAME),
        &format!("Software\\Classes\\Applications\\{exe_file}\\Capabilities"),
    )?;
    Ok(())
}

#[cfg(not(windows))]
pub fn register_pdf_handler(_exe: &Path) -> Result<(), UserError> {
    Err(UserError::io("default PDF handler registration is Windows-only"))
}

/// Open the system "choose default app" confirmation dialog for this app.
#[cfg(windows)]
pub fn launch_default_confirmation() -> Result<(), UserError> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::UI::Shell::{
        ApplicationAssociationRegistrationUI, IApplicationAssociationRegistrationUI,
    };

    // Best effort: if COM is already initialized another way, proceed anyway.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let ui: IApplicationAssociationRegistrationUI = unsafe {
        CoCreateInstance(&ApplicationAssociationRegistrationUI, None, CLSCTX_INPROC_SERVER)
    }
    .map_err(|e| UserError::io(format!("open default-app chooser ({e})")))?;
    let app_wide: Vec<u16> = APP_NAME.encode_utf16().chain([0]).collect();
    unsafe {
        ui.LaunchAdvancedAssociationUI(windows::core::PCWSTR(app_wide.as_ptr()))
    }
    .map_err(|e| UserError::io(format!("default-app chooser ({e})")))?;
    Ok(())
}

#[cfg(not(windows))]
pub fn launch_default_confirmation() -> Result<(), UserError> {
    Err(UserError::io("default PDF handler registration is Windows-only"))
}

/// Register the `.pdf` handler and ask Windows to let the user confirm it
/// as the default app.
pub fn set_as_default_pdf_handler(exe: &Path) -> Result<(), UserError> {
    register_pdf_handler(exe)?;
    launch_default_confirmation()
}
