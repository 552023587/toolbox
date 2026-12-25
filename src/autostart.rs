use crate::i18n::{self, Key};
use anyhow::{Result, bail};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "Toolbox";

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_run_key(access: u32) -> std::result::Result<HKEY, u32> {
    unsafe {
        let mut key: HKEY = std::ptr::null_mut();
        let subkey = wide(RUN_KEY);
        let status = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, access, &mut key);
        if status == ERROR_SUCCESS {
            Ok(key)
        } else {
            Err(status)
        }
    }
}

fn read_value(name: &str) -> Option<String> {
    unsafe {
        let key = open_run_key(KEY_QUERY_VALUE).ok()?;
        let name = wide(name);
        let mut buffer = vec![0u16; 1024];
        let mut size = (buffer.len() * 2) as u32;
        let mut kind = 0u32;
        let status = RegQueryValueExW(
            key,
            name.as_ptr(),
            std::ptr::null(),
            &mut kind,
            buffer.as_mut_ptr() as *mut u8,
            &mut size,
        );
        let _ = RegCloseKey(key);

        if status != ERROR_SUCCESS || kind != REG_SZ {
            return None;
        }

        let units = (size as usize / 2).min(buffer.len());
        let end = buffer[..units]
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(units);
        Some(String::from_utf16_lossy(&buffer[..end]))
    }
}

fn write_value(name: &str, command: &str) -> Result<()> {
    unsafe {
        let key = open_run_key(KEY_SET_VALUE)
            .map_err(|status| anyhow::anyhow!("{}", i18n::fmt(Key::ErrRegistryOpen, &[&status])))?;
        let name = wide(name);
        let data: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
        let status = RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            REG_SZ,
            data.as_ptr() as *const u8,
            (data.len() * 2) as u32,
        );
        let _ = RegCloseKey(key);
        if status != ERROR_SUCCESS {
            bail!("{}", i18n::fmt(Key::ErrRegistryWrite, &[&status]));
        }
    }
    Ok(())
}

fn delete_value(name: &str) -> Result<()> {
    unsafe {
        let key = open_run_key(KEY_SET_VALUE)
            .map_err(|status| anyhow::anyhow!("{}", i18n::fmt(Key::ErrRegistryOpen, &[&status])))?;
        let name = wide(name);
        let status = RegDeleteValueW(key, name.as_ptr());
        let _ = RegCloseKey(key);
        if status != ERROR_SUCCESS && status != ERROR_FILE_NOT_FOUND {
            bail!("{}", i18n::fmt(Key::ErrRegistryDelete, &[&status]));
        }
    }
    Ok(())
}

fn current_command() -> Result<String> {
    let exe = std::env::current_exe()?;
    Ok(format!("\"{}\"", exe.display()))
}

/// 当前用户的 Run 项是否已指向本程序。
pub fn enabled() -> bool {
    let Some(stored) = read_value(VALUE_NAME) else {
        return false;
    };
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    stored
        .trim_matches('"')
        .eq_ignore_ascii_case(&exe.to_string_lossy())
}

pub fn set_enabled(enable: bool) -> Result<()> {
    if enable {
        write_value(VALUE_NAME, &current_command()?)
    } else {
        delete_value(VALUE_NAME)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Cleanup(&'static str);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = delete_value(self.0);
        }
    }

    #[test]
    fn registry_round_trip() {
        let name = "ToolboxAutostartSelfTest";
        let _guard = Cleanup(name);
        let command = "\"C:\\fake\\toolbox.exe\"";

        write_value(name, command).expect("写入测试注册表值");
        assert_eq!(read_value(name).as_deref(), Some(command));

        delete_value(name).expect("删除测试注册表值");
        assert!(read_value(name).is_none());
    }
}
