//! Unify verified legacy entries under the original per-user Run value.
//! Never create a startup preference for someone who has not opted in.
use super::*;
use semver::Version;
use std::{fs, os::windows::ffi::OsStrExt, path::PathBuf};
use windows::{
    Win32::{System::Com::*, UI::Shell::*},
    core::{HSTRING, Interface},
};

const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
const ALIASES: &[&str] = &[
    NAME,
    "YukiLume",
    "RAM-Atlas-GPUI",
    "RAMAtlas",
    "RAM Atlas GPUI",
];
const CONFLICT: &str = "启动项有变化或无法确认归属，请检查 Windows 启动应用。";

fn local(path: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let mut units = path.as_os_str().encode_wide();
    let root = [
        units.next().unwrap_or(0),
        units.next().unwrap_or(0),
        units.next().unwrap_or(0),
        0,
    ];
    path.is_absolute() && root[1..3] == [58, 92] && unsafe { GetDriveTypeW(root.as_ptr()) == 3 }
}

// Read version resources, without ever executing a previous binary.
fn version(path: &Path) -> Option<Version> {
    use windows_sys::Win32::Storage::FileSystem::*;
    let name = HSTRING::from(path.as_os_str());
    unsafe {
        let size = GetFileVersionInfoSizeW(name.as_ptr(), std::ptr::null_mut());
        if size == 0 || size > 1024 * 1024 {
            return None;
        }
        let mut data = vec![0u32; (size as usize).div_ceil(4)];
        if GetFileVersionInfoW(name.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let query = |name: &str| {
            let mut ptr = std::ptr::null_mut();
            let mut len = 0;
            if VerQueryValueW(
                data.as_ptr().cast(),
                HSTRING::from(name).as_ptr(),
                &mut ptr,
                &mut len,
            ) == 0
                || ptr.is_null()
                || len == 0
            {
                return None;
            }
            Some((ptr.cast::<u16>(), len as usize))
        };
        let (lang, n) = query(r"\VarFileInfo\Translation")?;
        if n < 4 {
            return None;
        }
        let prefix = format!(
            r"\StringFileInfo\{:04x}{:04x}\",
            lang.read_unaligned(),
            lang.add(1).read_unaligned()
        );
        let field = |key: &str| {
            let (ptr, len) = query(&format!("{prefix}{key}"))?;
            let units = std::slice::from_raw_parts(ptr, len);
            String::from_utf16(units.strip_suffix(&[0]).unwrap_or(units)).ok()
        };
        if !matches!(field("ProductName")?.as_str(), "RAM Atlas" | "YukiLume") {
            return None;
        }
        Version::parse(&field("ProductVersion")?).ok()
    }
}

fn known_name(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
        return false;
    };
    [
        "YukiLume.exe",
        "RAM-Atlas-GPUI.exe",
        "RAM Atlas.exe",
        "RAMAtlas.exe",
        "ram-atlas.exe",
    ]
    .iter()
    .any(|n| n.eq_ignore_ascii_case(name))
}

fn eligible(path: &str, exe: &str, installing: bool) -> bool {
    let old = Path::new(path);
    if !local(old) {
        return false;
    }
    if path.eq_ignore_ascii_case(exe) {
        return true;
    }
    match old.try_exists() {
        Ok(false) => known_name(old),
        Ok(true) => version(old).is_some_and(|v| {
            let current = Version::parse(crate::update::CURRENT).unwrap();
            match v.cmp_precedence(&current) {
                std::cmp::Ordering::Greater => false,
                std::cmp::Ordering::Equal => installing,
                std::cmp::Ordering::Less => true,
            }
        }),
        Err(_) => false,
    }
}

fn startup_dir() -> windows::core::Result<PathBuf> {
    unsafe {
        let ptr = SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DEFAULT, None)?;
        let path = ptr.to_string();
        CoTaskMemFree(Some(ptr.0.cast()));
        Ok(PathBuf::from(path?))
    }
}

fn shortcut(path: &Path) -> windows::core::Result<(String, String)> {
    // Read the stored target only. Do not Resolve, execute or load a shortcut icon.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?
            .Load(&HSTRING::from(path.as_os_str()), STGM_READ)?;
        let mut buf = vec![0u16; 32768];
        link.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
        let string = |v: &[u16]| {
            String::from_utf16(&v[..v.iter().position(|&x| x == 0).unwrap_or(v.len())])
                .unwrap_or_default()
        };
        let target = string(&buf);
        buf.fill(0);
        link.GetArguments(&mut buf)?;
        Ok((target, string(&buf)))
    }
}

fn optional<T>(result: io::Result<T>) -> Result<Option<T>, String> {
    match result {
        Ok(v) => Ok(Some(v)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(registry_error(e)),
    }
}

fn value(root: &RegKey, key: &str, name: &str) -> Result<Option<String>, String> {
    optional(
        root.open_subkey_with_flags(key, KEY_QUERY_VALUE)
            .and_then(|r| r.get_raw_value(name)),
    )?
    .map(|raw| decode(&raw).ok_or_else(|| CONFLICT.to_owned()))
    .transpose()
}

fn allowed(root: &RegKey, group: &str, name: &str) -> Result<bool, String> {
    let approved = optional(
        root.open_subkey_with_flags(format!(r"{APPROVED}\{group}"), KEY_QUERY_VALUE)
            .and_then(|r| r.get_raw_value(name)),
    )?;
    Ok(approved.is_none_or(|v| matches!(v.bytes.first(), Some(2 | 6))))
}

#[derive(Default)]
struct Plan {
    mode: Option<Mode>,
    aliases: Vec<(&'static str, String)>,
    links: Vec<(PathBuf, Vec<u8>)>,
}

// Older shortcuts and some Run aliases started the visible app without a flag.
// Accept only an exact executable path, never a wrapper, script or extra arguments.
fn legacy_mode(cmd: &str, exe: &str, installing: bool) -> Option<Mode> {
    match classify(cmd, exe) {
        State::Current(mode) => Some(mode),
        State::Other { path, mode } if eligible(&path, exe, installing) => Some(mode),
        State::Unknown => {
            let text = cmd.trim();
            let path = if let Some(inner) = text.strip_prefix('"') {
                inner.strip_suffix('"')?
            } else if !text.contains(char::is_whitespace) {
                text
            } else {
                return None;
            };
            if path.contains(['"', '\0']) || !known_name(Path::new(path)) {
                return None;
            }
            eligible(path, exe, installing).then_some(Mode::Window)
        }
        _ => None,
    }
}

fn migrate_at(root: &RegKey, startup: &Path, exe: &str, installing: bool) -> Result<(), String> {
    let original = value(root, RUN, NAME)?;
    let mut plan = Plan::default();
    for &name in ALIASES {
        let Some(cmd) = value(root, RUN, name)? else {
            continue;
        };
        let Some(mode) = legacy_mode(&cmd, exe, installing) else {
            if name == NAME {
                return Err(CONFLICT.into());
            }
            continue;
        };
        if name != NAME {
            if !allowed(root, "Run", name)? {
                continue;
            }
            plan.aliases.push((name, cmd));
        }
        plan.mode.get_or_insert(mode);
    }
    if local(startup) {
        for name in ALIASES {
            let filename = format!("{name}.lnk");
            let path = startup.join(&filename);
            let Ok(meta) = path.symlink_metadata() else {
                continue;
            };
            if !meta.is_file()
                || meta.len() > 1024 * 1024
                || !allowed(root, "StartupFolder", &filename)?
            {
                continue;
            }
            let bytes = fs::read(&path).map_err(registry_error)?;
            let Ok((target, args)) = shortcut(&path) else {
                continue;
            };
            let mode = match args.trim() {
                "--hidden" => Mode::Tray,
                "" | "--login" => Mode::Window,
                _ => continue,
            };
            if !eligible(&target, exe, installing) {
                continue;
            }
            plan.mode.get_or_insert(mode);
            plan.links.push((path, bytes));
        }
    }
    let Some(mode) = plan.mode else { return Ok(()) };
    let cmd = command(exe, mode)?;
    if original.as_ref() == Some(&cmd) && plan.aliases.is_empty() && plan.links.is_empty() {
        return Ok(());
    }
    if (!plan.links.is_empty() || !plan.aliases.is_empty()) && !allowed(root, "Run", NAME)? {
        return Err("Windows 已禁用原启动项，请在启动应用中检查。".into());
    }
    apply(root, original, cmd, plan)
}

fn apply(root: &RegKey, original: Option<String>, cmd: String, plan: Plan) -> Result<(), String> {
    let (run, _) = root
        .create_subkey_with_flags(RUN, KEY_QUERY_VALUE | KEY_SET_VALUE)
        .map_err(registry_error)?;
    if value(root, RUN, NAME)? != original {
        return Err(CONFLICT.into());
    }
    run.set_value(NAME, &cmd).map_err(registry_error)?;
    let mut removed = 0;
    let mut unlinked = 0;
    let verify = || {
        if value(root, RUN, NAME)?.as_ref() == Some(&cmd) {
            Ok(())
        } else {
            Err(CONFLICT.to_string())
        }
    };
    let result = (|| {
        verify()?;
        for (name, old) in &plan.aliases {
            if value(root, RUN, name)?.as_ref() != Some(old) {
                return Err(CONFLICT.into());
            }
            run.delete_value(name).map_err(registry_error)?;
            removed += 1;
        }
        for (path, bytes) in &plan.links {
            if fs::read(path).map_err(registry_error)? != *bytes {
                return Err(CONFLICT.into());
            }
            fs::remove_file(path).map_err(registry_error)?;
            unlinked += 1;
        }
        verify()
    })();
    if result.is_err() {
        // Never clobber a simultaneous edit. Keep a verified new entry if restoring
        // a removed source fails, so a partial failure cannot disable startup.
        let mut restored = true;
        for (path, bytes) in &plan.links[..unlinked] {
            use std::io::Write;
            restored &= fs::File::create_new(path)
                .and_then(|mut f| f.write_all(bytes))
                .is_ok();
        }
        for (name, old) in &plan.aliases[..removed] {
            restored &=
                matches!(value(root, RUN, name), Ok(None)) && run.set_value(name, old).is_ok();
        }
        if restored && verify().is_ok() {
            match original {
                Some(old) => run.set_value(NAME, &old),
                None => run.delete_value(NAME),
            }
            .map_err(registry_error)?;
        }
        if !restored {
            return Err("启动项回退不完整，请检查 Windows 启动应用。".into());
        }
    }
    result
}

pub fn migrate(installing: bool) -> Result<(), String> {
    if cfg!(debug_assertions) || std::env::var_os("ATLAS_CONFIG_DIR").is_some() {
        return Ok(());
    }
    let exe = executable()?;
    let path = Path::new(&exe);
    if !local(path) || !known_name(path) || path.starts_with(std::env::temp_dir()) {
        return Ok(());
    }
    // Balance COM initialization before GPUI starts. Never invent a startup path.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }.map_err(|e| e.to_string())?;
    let result = startup_dir()
        .map_err(|e| e.to_string())
        .and_then(|startup| {
            migrate_at(
                &RegKey::predef(HKEY_CURRENT_USER),
                &startup,
                &exe,
                installing,
            )
        });
    unsafe {
        CoUninitialize();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    const NEW: &str = r"C:\Apps\新 版本\YukiLume.exe";
    const OLD: &str = r"C:\Missing-Test-RamAtlas\RAM-Atlas-GPUI.exe";

    struct TestKey(RegKey, String);
    impl Drop for TestKey {
        fn drop(&mut self) {
            RegKey::predef(HKEY_CURRENT_USER)
                .delete_subkey_all(&self.1)
                .unwrap();
        }
    }

    fn sandbox() -> TestKey {
        let path = format!(
            r"Software\YukiLume-Tests-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        );
        let (root, _) = RegKey::predef(HKEY_CURRENT_USER)
            .create_subkey(&path)
            .unwrap();
        TestKey(root, path)
    }

    #[test]
    fn unambiguous_legacy_commands_only() {
        assert_eq!(
            legacy_mode(&format!(r#""{OLD}""#), NEW, false),
            Some(Mode::Window)
        );
        assert_eq!(legacy_mode(OLD, NEW, false), Some(Mode::Window));
        for cmd in [
            r#""C:\Apps\YukiLume.exe" --hidden --extra"#,
            r"C:\Apps Folder\YukiLume.exe",
            r"\\example\share\YukiLume.exe",
            r"C:\Other\app.exe",
        ] {
            assert!(legacy_mode(cmd, NEW, false).is_none());
        }
    }

    #[test]
    fn off_unknown_moved_and_duplicate() {
        let root = sandbox();
        let dir = tempfile::tempdir().unwrap();
        let apply = |exe| migrate_at(&root.0, dir.path(), exe, false);
        apply(NEW).unwrap();
        assert_eq!(value(&root.0, RUN, NAME).unwrap(), None);
        let (run, _) = root.0.create_subkey(RUN).unwrap();
        let other = command(r"C:\Other\editor.exe", Mode::Tray).unwrap();
        run.set_value(NAME, &other).unwrap();
        assert!(apply(NEW).is_err());
        assert_eq!(value(&root.0, RUN, NAME).unwrap(), Some(other));
        let old = command(OLD, Mode::Tray).unwrap();
        run.set_value(NAME, &old).unwrap();
        run.set_value("YukiLume", &command(OLD, Mode::Window).unwrap())
            .unwrap();
        assert!(migrate_at(&root.0, dir.path(), &"x".repeat(270), false).is_err());
        assert_eq!(value(&root.0, RUN, NAME).unwrap(), Some(old));
        apply(NEW).unwrap();
        apply(NEW).unwrap();
        assert_eq!(
            value(&root.0, RUN, NAME).unwrap(),
            Some(command(NEW, Mode::Tray).unwrap())
        );
        assert!(value(&root.0, RUN, "YukiLume").unwrap().is_none());
        assert_eq!(run.enum_values().count(), 1);
    }

    #[test]
    fn disabled_alias_stays_disabled() {
        let root = sandbox();
        let dir = tempfile::tempdir().unwrap();
        let (run, _) = root.0.create_subkey(RUN).unwrap();
        run.set_value("YukiLume", &command(OLD, Mode::Tray).unwrap())
            .unwrap();
        let (approved, _) = root.0.create_subkey(format!(r"{APPROVED}\Run")).unwrap();
        approved.set_value("YukiLume", &3u32).unwrap();
        migrate_at(&root.0, dir.path(), NEW, false).unwrap();
        assert!(value(&root.0, RUN, NAME).unwrap().is_none());
        assert!(value(&root.0, RUN, "YukiLume").unwrap().is_some());
    }

    #[test]
    fn shortcut_only_and_locked_file_rollback() {
        let root = sandbox();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("RAM Atlas.lnk");
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().unwrap();
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(OLD)).unwrap();
            link.SetArguments(&HSTRING::from("--login")).unwrap();
            link.cast::<IPersistFile>()
                .unwrap()
                .Save(&HSTRING::from(path.as_os_str()), true)
                .unwrap();
        }
        let (run, _) = root.0.create_subkey(RUN).unwrap();
        let alias = command(OLD, Mode::Tray).unwrap();
        run.set_value("YukiLume", &alias).unwrap();
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        assert!(migrate_at(&root.0, dir.path(), NEW, false).is_err());
        assert_eq!(value(&root.0, RUN, "YukiLume").unwrap(), Some(alias));
        assert!(value(&root.0, RUN, NAME).unwrap().is_none());
        drop(locked);
        run.delete_value("YukiLume").unwrap();
        migrate_at(&root.0, dir.path(), NEW, false).unwrap();
        assert_eq!(
            value(&root.0, RUN, NAME).unwrap(),
            Some(command(NEW, Mode::Window).unwrap())
        );
        assert!(!path.exists());
        unsafe {
            CoUninitialize();
        }
    }

    #[test]
    #[ignore = "requires previous and current Windows release binaries"]
    fn real_product_resources_and_no_downgrade() {
        let old = std::env::var("YUKILUME_LEGACY_FIXTURE").unwrap();
        let current = std::env::var("YUKILUME_CURRENT_FIXTURE").unwrap();
        assert!(
            version(Path::new(&old)).unwrap() < Version::parse(crate::update::CURRENT).unwrap()
        );
        assert!(eligible(&old, NEW, false));
        let root = sandbox();
        let dir = tempfile::tempdir().unwrap();
        let (run, _) = root.0.create_subkey(RUN).unwrap();
        run.set_value(NAME, &command(&old, Mode::Tray).unwrap())
            .unwrap();
        migrate_at(&root.0, dir.path(), &current, false).unwrap();
        assert_eq!(
            read(&root.0, RUN, &current).unwrap(),
            State::Current(Mode::Tray)
        );
        assert!(!eligible(&current, NEW, false));
        assert!(eligible(&current, NEW, true));
        assert!(!eligible(r"C:\Windows\System32\cmd.exe", NEW, true));
    }
}
