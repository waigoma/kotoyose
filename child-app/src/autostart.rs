use std::{
    ffi::{OsStr, OsString},
    io,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Command,
    ptr::{null, null_mut},
};

use anyhow::{Context, Result, ensure};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR},
    System::{
        Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
            RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW,
            RegSetValueExW,
        },
        SystemInformation::GetSystemDirectoryW,
        Threading::CREATE_NO_WINDOW,
    },
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE: &str = "KotoyoseChild";
const LEGACY: &str = r"\KotoyoseChild";

pub const BACKGROUND: &str = "kotoyose-child-background.exe";

pub fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

fn check(code: WIN32_ERROR) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

struct Key(HKEY);

impl Key {
    fn open() -> Result<Self> {
        let mut handle = null_mut();
        check(unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                wide(RUN).as_ptr(),
                0,
                null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                null(),
                &mut handle,
                null_mut(),
            )
        })
        .context("自動起動のレジストリを開けません。")?;
        Ok(Self(handle))
    }
    fn existing() -> Result<Option<Self>> {
        let mut handle = null_mut();
        let code = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide(RUN).as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut handle,
            )
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        check(code).context("自動起動のレジストリを開けません。")?;
        Ok(Some(Self(handle)))
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

pub fn enabled() -> Result<bool> {
    let mut length = 0;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(RUN).as_ptr(),
            wide(VALUE).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            null_mut(),
            &mut length,
        )
    };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    check(code).context("自動起動の設定を読み込めません。")?;
    Ok(length > 2)
}

fn background_path() -> Result<PathBuf> {
    let path = std::env::current_exe()?.with_file_name(BACKGROUND);
    ensure!(
        path.is_absolute() && path.is_file(),
        "{BACKGROUND} を同じフォルダーに配置してください。"
    );
    Ok(path)
}

fn quoted(path: &Path) -> Vec<u16> {
    let mut value = OsString::from("\"");
    value.push(path);
    value.push("\"");
    wide(value)
}

pub fn set(enabled: bool) -> Result<String> {
    if !enabled {
        if let Some(key) = Key::existing()? {
            let code = unsafe { RegDeleteValueW(key.0, wide(VALUE).as_ptr()) };
            if code != ERROR_FILE_NOT_FOUND {
                check(code).context("自動起動の設定を解除できません。")?;
            }
        }
        return Ok("Windows サインイン時の自動起動を無効にしました。".into());
    }

    enable(write_run, remove_legacy)
}

fn enable(
    write_run: impl FnOnce() -> Result<()>,
    remove_legacy: impl FnOnce() -> Result<bool>,
) -> Result<String> {
    write_run()?;
    Ok(match remove_legacy() {
        Ok(true) => {
            "自動起動を有効にし、旧 Python 版の KotoyoseChild タスクを削除しました。".into()
        }
        Ok(false) => "Windows サインイン時の自動起動を有効にしました。".into(),
        Err(error) => {
            format!("自動起動を有効にしました。旧タスクの削除を確認できません。{error:#}")
        }
    })
}

fn write_run() -> Result<()> {
    let path = background_path()?;
    let key = Key::open()?;
    let command = quoted(&path);
    check(unsafe {
        RegSetValueExW(
            key.0,
            wide(VALUE).as_ptr(),
            0,
            REG_SZ,
            command.as_ptr().cast(),
            (command.len() * size_of::<u16>()) as u32,
        )
    })
    .context("自動起動を登録できません。")
}

fn remove_legacy() -> Result<bool> {
    let mut buffer = [0u16; 260];
    let size = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    ensure!(
        size > 0 && size < buffer.len(),
        "Windows のシステムフォルダーを取得できません。"
    );
    let path = PathBuf::from(OsString::from_wide(&buffer[..size])).join("schtasks.exe");
    // Enumerating avoids interpreting a localized "task not found" error as absence.
    let query = Command::new(&path)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["/Query", "/FO", "CSV", "/NH"])
        .output()
        .context("タスク スケジューラを照会できません。")?;
    ensure!(
        query.status.success(),
        "旧 KotoyoseChild タスクの有無を確認できません。"
    );
    let first_column = format!("\"{LEGACY}\",");
    if !query.stdout.split(|b| *b == b'\n').any(|row| {
        row.get(..first_column.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(first_column.as_bytes()))
    }) {
        return Ok(false);
    }
    let delete = Command::new(path)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["/Delete", "/TN", LEGACY, "/F"])
        .output()
        .context("旧 KotoyoseChild タスクを削除できません。")?;
    ensure!(
        delete.status.success(),
        "旧 KotoyoseChild タスクを削除できません。"
    );
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn registration_failure_leaves_legacy_task_alone() {
        let result = enable(
            || anyhow::bail!("write failed"),
            || panic!("must preserve legacy task"),
        );
        assert!(result.is_err());
    }

    #[test]
    fn cleanup_failure_preserves_successful_registration_and_reports_it() {
        let registered = Cell::new(false);
        let result = enable(
            || {
                registered.set(true);
                Ok(())
            },
            || {
                assert!(registered.get());
                anyhow::bail!("delete failed")
            },
        )
        .unwrap();
        assert!(result.contains("delete failed"));
    }
}
