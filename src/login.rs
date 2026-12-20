//! Login startup belongs to this Windows account. Importing preferences never
//! changes registration. Only verified upgrades can migrate old registrations.
mod migrate;
pub use migrate::migrate;
use std::{io, path::Path};
use winreg::{
    RegKey,
    enums::{HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ},
};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
// Keep the existing Run value so Windows remembers the user's startup choice.
const NAME: &str = "RAM Atlas";

#[derive(Debug, Clone, Copy, Default, Eq, PartialEq)]
pub enum Mode {
    #[default]
    Off,
    Tray,
    Window,
}

#[derive(Debug, Clone, Default, Eq, PartialEq)]
pub enum State {
    #[default]
    Off,
    Current(Mode),
    Other {
        path: String,
        mode: Mode,
    },
    Unknown,
    Unavailable(String),
}

fn command(path: &str, mode: Mode) -> Result<String, String> {
    let arg = match mode {
        Mode::Tray => "--hidden", // also written by versions through 0.3.3
        Mode::Window => "--login",
        Mode::Off => return Err("关闭自启无需启动命令".into()),
    };
    let cmd = format!(r#""{path}" {arg}"#);
    // The documented Run limit applies to the whole command including quotes.
    if cmd.encode_utf16().count() > 260 {
        return Err("启动命令超过 260 个字符，请将程序移到较短的路径后重试。".into());
    }
    Ok(cmd)
}

fn classify(cmd: &str, exe: &str) -> State {
    let Some((path, arg)) = cmd.trim().strip_prefix('"').and_then(|s| s.split_once('"')) else {
        return State::Unknown;
    };
    let mode = match arg.trim() {
        "--hidden" => Mode::Tray,
        "--login" => Mode::Window,
        _ => return State::Unknown,
    };
    if !arg.starts_with(char::is_whitespace)
        || !Path::new(path).is_absolute()
        || !path.to_ascii_lowercase().ends_with(".exe")
        || path.contains('\0')
    {
        return State::Unknown;
    }
    if path.eq_ignore_ascii_case(exe) {
        State::Current(mode)
    } else {
        State::Other {
            path: path.to_owned(),
            mode,
        }
    }
}

fn registry_error(error: io::Error) -> String {
    format!("无法访问登录启动项，请检查当前账户的权限。{error}")
}

fn read(root: &RegKey, key: &str, exe: &str) -> Result<State, String> {
    let value = match root
        .open_subkey_with_flags(key, KEY_QUERY_VALUE)
        .and_then(|run| run.get_raw_value(NAME))
    {
        Ok(value) => value,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::Off),
        Err(e) => return Err(registry_error(e)),
    };
    Ok(decode(&value).map_or(State::Unknown, |cmd| classify(&cmd, exe)))
}

fn decode(value: &winreg::RegValue) -> Option<String> {
    if value.vtype != REG_SZ || value.bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = value
        .bytes
        .chunks_exact(2)
        .map(|v| u16::from_le_bytes([v[0], v[1]]))
        .collect();
    String::from_utf16(units.strip_suffix(&[0]).unwrap_or(&units)).ok()
}

fn update(root: &RegKey, key: &str, exe: &str, expected: &State, mode: Mode) -> Result<(), String> {
    let current = read(root, key, exe)?;
    if current != *expected {
        return Err("启动项已在其他地方更改，已刷新，请重新选择。".into());
    }
    if matches!(current, State::Unknown) {
        return Err("同名启动项的命令无法识别，已保留原值。".into());
    }
    let target = if mode == Mode::Off {
        State::Off
    } else {
        State::Current(mode)
    };
    if current == target {
        return Ok(());
    }
    if mode == Mode::Off {
        let result = root
            .open_subkey_with_flags(key, KEY_SET_VALUE)
            .and_then(|run| run.delete_value(NAME));
        if let Err(e) = result
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(registry_error(e));
        }
    } else {
        let cmd = command(exe, mode)?;
        root.create_subkey_with_flags(key, KEY_SET_VALUE)
            .and_then(|(run, _)| run.set_value(NAME, &cmd))
            .map_err(registry_error)?;
    }
    if read(root, key, exe)? != target {
        return Err("启动项写入后未通过核对，请检查 Windows 启动应用。".into());
    }
    Ok(())
}

fn executable() -> Result<String, String> {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.into_os_string().into_string().ok())
        .ok_or_else(|| "无法读取当前程序路径".to_owned())
}

pub fn status() -> State {
    executable()
        .and_then(|exe| read(&RegKey::predef(HKEY_CURRENT_USER), RUN, &exe))
        .unwrap_or_else(State::Unavailable)
}

pub fn set(expected: &State, mode: Mode) -> Result<(), String> {
    update(
        &RegKey::predef(HKEY_CURRENT_USER),
        RUN,
        &executable()?,
        expected,
        mode,
    )
}

pub fn reset() -> Result<(), String> {
    match status() {
        State::Off => Ok(()),
        current @ State::Current(_) => set(&current, Mode::Off),
        State::Other { .. } => Err("已保留其他路径的启动项，可在「启动与后台」中移除。".into()),
        State::Unknown => Err("已保留无法识别的同名启动项。".into()),
        State::Unavailable(error) => Err(error),
    }
}

/// A session-local event represents a running login instance. If Windows
/// delays launching the configured app, a manual launch can claim it first.
/// Manual launches without a registration retain ordinary multi-window usage.
pub struct Instance(std::os::windows::io::OwnedHandle);

impl Instance {
    pub fn start(automatic: bool) -> Result<Option<Self>, ()> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let Ok(path) = executable() else {
            return Ok(None);
        };
        let mut hash = DefaultHasher::new();
        (
            path.to_lowercase(),
            crate::prefs::config_path(),
            crate::core::elevated(),
        )
            .hash(&mut hash);
        let registered = !automatic && matches!(status(), State::Current(_));
        Self::claim(
            &format!(r"Local\RAMAtlas.Login.{:016x}", hash.finish()),
            automatic,
            registered,
        )
    }

    fn claim(name: &str, automatic: bool, registered: bool) -> Result<Option<Self>, ()> {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows_sys::Win32::{
            Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
            System::Threading::{CreateEventW, EVENT_MODIFY_STATE, OpenEventW, SetEvent},
        };
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let create = automatic || registered;
        let raw = unsafe {
            if create {
                CreateEventW(std::ptr::null(), 0, 0, wide.as_ptr())
            } else {
                OpenEventW(EVENT_MODIFY_STATE, 0, wide.as_ptr())
            }
        };
        if raw.is_null() {
            return Ok(None);
        }
        let existing = !create || unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let event = unsafe { OwnedHandle::from_raw_handle(raw) };
        if !existing {
            return Ok(Some(Self(event)));
        }
        // An automatic launch must never raise a window the user just hid.
        if automatic || unsafe { SetEvent(raw) } != 0 {
            return Err(());
        }
        Ok(None)
    }

    pub fn show_requested(&self) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0, System::Threading::WaitForSingleObject,
        };
        unsafe { WaitForSingleObject(self.0.as_raw_handle(), 0) == WAIT_OBJECT_0 }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = r"C:\程序 文件\RAM Atlas\RAM-Atlas-GPUI.exe";

    #[test]
    fn handles_previous_registration_and_moved_executables() {
        let cmd = command(APP, Mode::Tray).unwrap();
        assert_eq!(cmd, format!(r#""{APP}" --hidden"#));
        assert_eq!(
            classify(&cmd, &APP.to_ascii_lowercase()),
            State::Current(Mode::Tray)
        );
        assert_eq!(
            classify(&cmd, r"D:\RAM Atlas.exe"),
            State::Other {
                path: APP.to_string(),
                mode: Mode::Tray,
            }
        );
        assert_eq!(
            classify(&command(APP, Mode::Window).unwrap(), APP),
            State::Current(Mode::Window)
        );
    }

    #[test]
    fn unknown_commands_are_not_ours() {
        for cmd in [
            r#""C:\app.exe" --hidden --extra"#,
            r#""C:\app.exe"--hidden"#,
            r#""C:\app.exe" --login2"#,
            r#""app.exe" --login"#,
            r#""C:\app.cmd" --hidden"#,
            "broken",
        ] {
            assert_eq!(classify(cmd, APP), State::Unknown);
        }
    }

    #[test]
    fn counts_quotes_flags_and_utf16_units_in_run_limit() {
        let extra = command(APP, Mode::Window).unwrap().encode_utf16().count();
        let boundary = format!("{}{}", "a".repeat(260 - extra), APP);
        assert!(command(&boundary, Mode::Window).is_ok());
        assert!(command(&boundary, Mode::Tray).is_err());
        assert!(command(&format!("{boundary}🎨"), Mode::Window).is_err());
    }

    #[test]
    fn manual_open_signals_only_the_running_login_instance() {
        let key = format!(r"Local\RAMAtlas.Test.{}", std::process::id());
        assert!(matches!(Instance::claim(&key, false, false), Ok(None)));
        let instance = Instance::claim(&key, true, false).unwrap().unwrap();
        assert!(Instance::claim(&key, true, false).is_err());
        assert!(!instance.show_requested());
        assert!(Instance::claim(&key, false, false).is_err());
        assert!(instance.show_requested());
        assert!(!instance.show_requested());
        drop(instance);
        assert!(matches!(Instance::claim(&key, false, false), Ok(None)));
    }

    #[test]
    fn delayed_login_does_not_duplicate_or_raise_manual_launch() {
        let key = format!(r"Local\RAMAtlas.ManualTest.{}", std::process::id());
        let first = Instance::claim(&key, false, true).unwrap().unwrap();
        assert!(Instance::claim(&key, true, false).is_err());
        assert!(!first.show_requested());
        assert!(Instance::claim(&key, false, true).is_err());
        assert!(first.show_requested());
    }

    /// Exercises the real Windows registry API in a volatile test key.
    /// The production login key is never accessed by this test.
    #[test]
    fn isolated_registry_roundtrip_repair_and_conflict() {
        use windows_sys::Win32::System::Registry::{KEY_ALL_ACCESS, REG_OPTION_VOLATILE};
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let key = format!(
            r"Software\RAMAtlas-Test-{}-{}",
            std::process::id(),
            crate::snapshot::now()
        );
        let (temp, _) = root
            .create_subkey_with_options_flags(&key, REG_OPTION_VOLATILE, KEY_ALL_ACCESS)
            .unwrap();
        struct Cleanup<'a>(&'a RegKey, &'a str);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.0.delete_subkey(self.1);
            }
        }
        let _cleanup = Cleanup(&root, &key);
        let moved = r"D:\Tools\RAM Atlas.exe";
        assert_eq!(read(&root, &key, APP).unwrap(), State::Off);
        update(&root, &key, APP, &State::Off, Mode::Tray).unwrap();
        assert_eq!(
            temp.get_value::<String, _>(NAME).unwrap(),
            format!(r#""{APP}" --hidden"#)
        );
        let old = read(&root, &key, moved).unwrap();
        assert!(matches!(old, State::Other { .. }));
        update(&root, &key, moved, &old, Mode::Tray).unwrap();
        let tray = State::Current(Mode::Tray);
        update(&root, &key, moved, &tray, Mode::Window).unwrap();
        assert!(update(&root, &key, moved, &tray, Mode::Off).is_err());
        let window = State::Current(Mode::Window);
        assert_eq!(read(&root, &key, moved).unwrap(), window);
        update(&root, &key, moved, &window, Mode::Off).unwrap();
        update(&root, &key, moved, &State::Off, Mode::Off).unwrap();
        temp.set_value(NAME, &12u32).unwrap();
        assert_eq!(read(&root, &key, moved).unwrap(), State::Unknown);
        assert!(update(&root, &key, moved, &State::Unknown, Mode::Tray).is_err());
        assert!(update(&root, &key, moved, &State::Unknown, Mode::Off).is_err());
        assert_eq!(temp.get_value::<u32, _>(NAME).unwrap(), 12);
    }
}
