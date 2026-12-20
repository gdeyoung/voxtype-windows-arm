//! Windows autostart: register the daemon to run at logon.
//!
//! Linux uses a systemd user service (see `src/setup/systemd.rs`). Windows
//! has no per-user service manager that a desktop app can register with
//! without elevation, so the equivalent is the per-user `Run` key:
//!
//!     HKCU\Software\Microsoft\Windows\CurrentVersion\Run
//!
//! A value there is started by Explorer at every interactive logon. It
//! needs no administrator rights and survives reboots, which is exactly
//! what a dictation daemon needs.

use crate::error::Result;
use std::path::PathBuf;

use windows::core::HSTRING;
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_OPTION_NON_VOLATILE,
    REG_SZ, RRF_RT_REG_SZ,
};

/// The value name under the `Run` key.
const VALUE_NAME: &str = "Voxtype";

/// The `Run` key, relative to HKEY_CURRENT_USER.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The full path to the currently running `voxtype.exe`.
fn current_exe() -> Result<PathBuf> {
    Ok(std::env::current_exe()?)
}

/// The command line registered in the `Run` key.
fn command_line(exe: &PathBuf) -> String {
    format!("\"{}\" daemon", exe.to_string_lossy())
}

/// Register the daemon to start at logon.
///
/// Safe to call when the entry already exists: the value is overwritten so
/// an upgraded or moved binary path takes effect.
pub fn install() -> Result<String> {
    let exe = current_exe()?;
    let command = command_line(&exe);
    set_run_value(&command)?;
    Ok(command)
}

/// Remove the logon entry, if it exists.
///
/// Returns `true` when an entry was removed, `false` when there was
/// nothing to remove.
pub fn uninstall() -> Result<bool> {
    delete_run_value()
}

/// Whether the logon entry exists.
pub fn is_installed() -> bool {
    get_run_value().map(|v| v.is_some()).unwrap_or(false)
}

/// Read the `Run` value, if present.
pub fn get_run_value() -> Result<Option<String>> {
    unsafe {
        let mut size: u32 = 0;
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            &HSTRING::from(VALUE_NAME),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        );
        if status != ERROR_SUCCESS {
            return Ok(None);
        }

        let mut buf = vec![0u16; (size as usize / 2) + 1];
        let mut size = size;
        let status = RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            &HSTRING::from(VALUE_NAME),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut std::ffi::c_void),
            Some(&mut size),
        );
        if status != ERROR_SUCCESS {
            return Ok(None);
        }
        let end = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        buf.truncate(end);
        Ok(Some(String::from_utf16_lossy(&buf)))
    }
}

/// Write the `Run` value.
fn set_run_value(command: &str) -> Result<()> {
    unsafe {
        // REG_SZ data is the UTF-16 string including its terminating NUL.
        let mut data: Vec<u16> = command.encode_utf16().collect();
        data.push(0);
        let bytes = std::slice::from_raw_parts(
            data.as_ptr() as *const u8,
            data.len() * std::mem::size_of::<u16>(),
        );
        let status = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            &HSTRING::from(VALUE_NAME),
            REG_SZ.0 as u32,
            Some(bytes.as_ptr() as *const std::ffi::c_void),
            bytes.len() as u32,
        );
        if status != ERROR_SUCCESS {
            return Err(reg_error("write the logon entry", status));
        }
    }
    Ok(())
}

/// Delete the `Run` value.
///
/// Returns `true` when a value was deleted, `false` when there was none.
fn delete_run_value() -> Result<bool> {
    unsafe {
        let status = RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(RUN_KEY),
            &HSTRING::from(VALUE_NAME),
        );
        if status == ERROR_SUCCESS {
            Ok(true)
        } else if status == ERROR_FILE_NOT_FOUND {
            Ok(false)
        } else {
            Err(reg_error("remove the logon entry", status))
        }
    }
}

/// Turn a registry failure into a Voxtype error with the action that failed.
fn reg_error(action: &str, status: windows::Win32::Foundation::WIN32_ERROR) -> crate::error::VoxtypeError {
    crate::error::VoxtypeError::Config(format!(
        "Failed to {action} in {RUN_KEY}: {} (code {})",
        windows::core::Error::from(status),
        status.0
    ))
}

/// Keep the constant referenced so the import list stays honest if the
/// module changes shape.
#[allow(dead_code)]
const _REG_OPTION_NON_VOLATILE: windows::Win32::System::Registry::REG_OPEN_CREATE_OPTIONS =
    REG_OPTION_NON_VOLATILE;
