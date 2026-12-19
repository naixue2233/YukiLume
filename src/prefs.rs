//! Persisted preferences and small OS integration helpers.
//!
//! Settings live in `%LOCALAPPDATA%\RAM Atlas\settings.json` as a small
//! versioned JSON document. OS-owned state (login startup, elevation and
//! global-hotkey registration) is never treated as truth in this file: it is
//! read back from Windows or reported by the tray thread so the UI cannot
//! claim something that did not happen.
use crate::model::{UnitStyle, View};
use crate::accent;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
        RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    },
    UI::{
        Input::KeyboardAndMouse::{
            MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_R, VK_SPACE,
        },
        Shell::ShellExecuteW,
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

pub const CONFIG_VERSION: u32 = 1;
pub const DEFAULT_FONT: &str = "Microsoft YaHei UI";
pub const DEFAULT_INTERVAL: u64 = 1;
pub const DEFAULT_BACKGROUND_INTERVAL: u64 = 5;
pub const INTERVALS: [u64; 5] = [1, 2, 5, 10, 30];
pub const MAX_CONFIG_BYTES: u64 = 1 << 20;

pub const REPO_URL: &str = "https://github.com/naixue2233/ram-atlas";
pub const ISSUES_URL: &str = "https://github.com/naixue2233/ram-atlas/issues";
pub const README_URL: &str = "https://github.com/naixue2233/ram-atlas#readme";

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "RAM Atlas";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Repo,
    Issues,
    Readme,
}

impl Link {
    pub fn url(self) -> &'static str {
        match self {
            Self::Repo => REPO_URL,
            Self::Issues => ISSUES_URL,
            Self::Readme => README_URL,
        }
    }
}

/// A preference change dispatched from the settings page. Keeping these small
/// and copyable lets every control reuse the existing `Cmd` dispatch path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Theme(ThemePref),
    FontScale(FontScale),
    AccentMode(AccentMode),
    AccentColor(u32),
    Font(usize),
    Ribbon(RibbonMode),
    Units(UnitStyle),
    StartView(View),
    Interval(u64),
    BackgroundInterval(u64),
    AutoStart(bool),
    CloseBehavior(CloseBehavior),
    Notify(bool),
    TrayPercent(bool),
    Hotkey(Hotkey),
    HideSystem(bool),
    Heat(bool),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePref {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::System, "跟随系统"),
        (Self::Light, "浅色"),
        (Self::Dark, "深色"),
    ];
}

/// Relative UI font/icon size. Layout spacing is mostly fixed logical pixels,
/// while text, icons, line heights and rem-based kit controls follow this
/// percentage (the same mechanism as Windows display scaling, but local to
/// the app's typography).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontScale {
    Small,
    #[default]
    Default,
    Large,
    ExtraLarge,
}

impl FontScale {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Small, "小"),
        (Self::Default, "标准"),
        (Self::Large, "大"),
        (Self::ExtraLarge, "特大"),
    ];
    pub const CHOICES: [(Self, &'static str); 4] = [
        (Self::Small, "小 90%"),
        (Self::Default, "标准 100%"),
        (Self::Large, "大 110%"),
        (Self::ExtraLarge, "特大 125%"),
    ];

    pub fn percent(self) -> u16 {
        match self {
            Self::Small => 90,
            Self::Default => 100,
            Self::Large => 110,
            Self::ExtraLarge => 125,
        }
    }

    pub fn label(self) -> &'static str {
        Self::ALL
            .into_iter()
            .find_map(|(scale, label)| (scale == self).then_some(label))
            .unwrap_or("标准")
    }
}

/// Where the theme's accent color comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentMode {
    #[default]
    System,
    Custom,
}

impl AccentMode {
    pub const ALL: [(Self, &'static str); 2] = [(Self::System, "跟随系统"), (Self::Custom, "自定义")];
}

/// What happens when the user closes the main window. `Ask` shows a confirmation
/// with a "remember my choice" option; `Hide`/`Exit` are the remembered answers
/// and are applied directly. Persisted as the `ask_on_close` + `close_to_tray`
/// pair so existing settings files keep working.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CloseBehavior {
    #[default]
    Ask,
    Hide,
    Exit,
}

impl CloseBehavior {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Ask, "每次询问"),
        (Self::Hide, "隐藏到托盘"),
        (Self::Exit, "退出程序"),
    ];

    pub fn label(self) -> &'static str {
        Self::ALL
            .into_iter()
            .find_map(|(behavior, label)| (behavior == self).then_some(label))
            .unwrap_or("每次询问")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RibbonMode {
    #[default]
    Auto,
    Always,
    Hidden,
}

impl RibbonMode {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Auto, "自动"),
        (Self::Always, "始终显示"),
        (Self::Hidden, "隐藏"),
    ];
}

pub const UNIT_CHOICES: [(UnitStyle, &'static str); 3] = [
    (UnitStyle::Iec, "二进制 IEC"),
    (UnitStyle::Traditional, "传统 1024"),
    (UnitStyle::Si, "十进制 SI"),
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hotkey {
    #[default]
    Off,
    CtrlAltR,
    CtrlAltSpace,
}

impl Hotkey {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Off, "停用"),
        (Self::CtrlAltR, "Ctrl+Alt+R"),
        (Self::CtrlAltSpace, "Ctrl+Alt+Space"),
    ];

    /// Windows modifier flags and virtual-key code for `RegisterHotKey`.
    pub fn registration(self) -> Option<(u32, u32)> {
        match self {
            Self::Off => None,
            Self::CtrlAltR => Some((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_R as u32)),
            Self::CtrlAltSpace => Some((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_SPACE as u32)),
        }
    }

    pub fn label(self) -> &'static str {
        Self::ALL
            .into_iter()
            .find_map(|(hotkey, label)| (hotkey == self).then_some(label))
            .unwrap_or("停用")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: ThemePref,
    pub font_scale: FontScale,
    pub font: Option<String>,
    pub ribbon: RibbonMode,
    pub units: UnitStyle,
    #[serde(default = "default_true")]
    pub heat: bool,
    #[serde(default)]
    pub accent_mode: AccentMode,
    #[serde(default = "default_accent_color")]
    pub accent_color: String,
    pub favorites: Vec<String>,
    pub recent_colors: Vec<String>,
    #[serde(default)]
    pub group_processes: bool,
    #[serde(default = "default_true")]
    pub tray_percent: bool,
    pub hide_system: bool,
    #[serde(default = "default_start_view")]
    pub start_view: View,
    #[serde(default = "default_interval")]
    pub interval: u64,
    #[serde(default = "default_background_interval")]
    pub background_interval: u64,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    /// Ask on close (and optionally remember the answer). Defaults to on so
    /// old settings files, which lack this field, start prompting as well.
    #[serde(default = "default_true")]
    pub ask_on_close: bool,
    #[serde(default = "default_true")]
    pub notify: bool,
    pub hotkey: Hotkey,
    pub sidebar_collapsed: bool,
    pub pinned: bool,
    /// Login startup is read back from the registry; never serialize it.
    #[serde(skip)]
    pub auto_start: bool,
}

fn default_true() -> bool {
    true
}

fn default_accent_color() -> String {
    accent::DEFAULT_HEX.to_string()
}

fn default_start_view() -> View {
    View::Processes
}

fn default_interval() -> u64 {
    DEFAULT_INTERVAL
}

fn default_background_interval() -> u64 {
    DEFAULT_BACKGROUND_INTERVAL
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            theme: ThemePref::System,
            font_scale: FontScale::Default,
            font: None,
            ribbon: RibbonMode::Auto,
            units: UnitStyle::Iec,
            heat: true,
            accent_mode: AccentMode::System,
            accent_color: accent::DEFAULT_HEX.to_string(),
            favorites: vec![],
            recent_colors: vec![],
            group_processes: false,
            tray_percent: true,
            hide_system: false,
            start_view: View::Processes,
            interval: DEFAULT_INTERVAL,
            background_interval: DEFAULT_BACKGROUND_INTERVAL,
            close_to_tray: true,
            ask_on_close: true,
            notify: true,
            hotkey: Hotkey::Off,
            sidebar_collapsed: false,
            pinned: false,
            auto_start: false,
        }
    }
}

impl Prefs {
    /// Base accent color before per-theme readability tuning.
    pub fn accent_base(&self) -> u32 {
        match self.accent_mode {
            AccentMode::System => accent::system(),
            AccentMode::Custom => {
                accent::parse_hex(&self.accent_color).unwrap_or(accent::DEFAULT_CUSTOM)
            }
        }
    }

    /// Effective close-window behavior: ask first, or a remembered hide/exit.
    pub fn close_behavior(&self) -> CloseBehavior {
        if self.ask_on_close {
            CloseBehavior::Ask
        } else if self.close_to_tray {
            CloseBehavior::Hide
        } else {
            CloseBehavior::Exit
        }
    }

    pub fn set_close_behavior(&mut self, behavior: CloseBehavior) {
        match behavior {
            CloseBehavior::Ask => self.ask_on_close = true,
            CloseBehavior::Hide => {
                self.ask_on_close = false;
                self.close_to_tray = true;
            }
            CloseBehavior::Exit => {
                self.ask_on_close = false;
                self.close_to_tray = false;
            }
        }
    }

    /// Restores safe values for hand-edited or imported files.
    pub fn sanitize(&mut self) {
        crate::swatches::normalize(&mut self.favorites);
        crate::swatches::normalize(&mut self.recent_colors);
        self.accent_color = accent::normalize_hex(&self.accent_color)
            .unwrap_or_else(|| accent::DEFAULT_HEX.to_string());
        if !INTERVALS.contains(&self.interval) {
            self.interval = DEFAULT_INTERVAL;
        }
        if !INTERVALS.contains(&self.background_interval) {
            self.background_interval = DEFAULT_BACKGROUND_INTERVAL;
        }
        if let Some(font) = &self.font {
            let trimmed = font.trim();
            if trimmed.is_empty() || trimmed.len() > 128 || trimmed == DEFAULT_FONT {
                self.font = None;
            } else if trimmed != font {
                self.font = Some(trimmed.to_string());
            }
        }
    }

    pub fn background_secs(&self) -> u64 {
        self.background_interval.clamp(1, 60)
    }
}

#[derive(Serialize, Deserialize)]
struct ConfigFile {
    version: u32,
    #[serde(default)]
    app_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exported_at: Option<u64>,
    settings: Prefs,
}

/// `%LOCALAPPDATA%\RAM Atlas\settings.json`, overridable for tests/portable
/// runs through `ATLAS_CONFIG_DIR`.
pub fn config_path() -> PathBuf {
    if let Some(dir) = std::env::var_os("ATLAS_CONFIG_DIR") {
        return PathBuf::from(dir).join("settings.json");
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("APPDATA"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("RAM Atlas").join("settings.json")
}

pub fn config_dir() -> PathBuf {
    config_path()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn load() -> Result<Prefs, String> {
    load_from(&config_path())
}

fn read_config(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("无法读取设置文件：{e}")),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut bytes)
        .map_err(|e| format!("无法读取设置文件：{e}"))?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err("设置文件过大（上限 1 MiB），已保留原文件".into());
    }
    Ok(Some(bytes))
}

// Read the envelope before decoding fields that may have changed in a newer version.
fn check_version(bytes: &[u8]) -> Result<(), String> {
    #[derive(Deserialize)]
    struct Envelope {
        version: u64,
    }
    if let Ok(header) = serde_json::from_slice::<Envelope>(bytes)
        && !(1..=u64::from(CONFIG_VERSION)).contains(&header.version)
    {
        return Err(format!(
            "设置文件版本 {} 不受支持。已保留原文件，更改仅本次有效。可恢复默认设置并备份原文件。",
            header.version
        ));
    }
    Ok(())
}

pub fn load_from(path: &Path) -> Result<Prefs, String> {
    let Some(bytes) = read_config(path)? else {
        return Ok(Prefs::default());
    };
    check_version(&bytes)?;
    let file: ConfigFile = match serde_json::from_slice(&bytes) {
        Ok(file) => file,
        Err(e) => {
            let backup = path.with_extension(format!("corrupt-{}.json", crate::snapshot::now()));
            let backup_note = match fs::rename(path, &backup) {
                Ok(()) => format!("原文件已备份为 {}", backup.display()),
                Err(_) => "原文件未能备份".into(),
            };
            return Err(format!("设置文件无法解析，已使用默认设置（{backup_note}）：{e}"));
        }
    };
    let mut prefs = file.settings;
    prefs.sanitize();
    Ok(prefs)
}

pub fn save(prefs: &Prefs) -> Result<(), String> {
    save_to(&config_path(), prefs)
}

pub fn save_to(path: &Path, prefs: &Prefs) -> Result<(), String> {
    if let Some(bytes) = read_config(path)? {
        check_version(&bytes)?;
        // Do not overwrite a corrupt file if the startup backup failed.
        serde_json::from_slice::<ConfigFile>(&bytes)
            .map_err(|_| "原配置无法解析，已停止自动保存。请先备份或恢复默认设置。".to_owned())?;
    }
    write_prefs(path, prefs)
}

pub fn reset_file(path: &Path) -> Result<(), String> {
    if path.try_exists().map_err(|e| e.to_string())? {
        let backup = path.with_extension(format!("backup-{}.json", crate::snapshot::now()));
        let mut input = fs::File::open(path).map_err(|e| e.to_string())?;
        crate::snapshot::atomic_write(&backup, |out| io::copy(&mut input, out).map(|_| ()))
            .map_err(|e| format!("无法备份原配置，已取消重置：{e}"))?;
    }
    write_prefs(path, &Prefs::default())
}

fn write_prefs(path: &Path, prefs: &Prefs) -> Result<(), String> {
    let mut clean = prefs.clone();
    clean.auto_start = false;
    clean.sanitize();
    let file = ConfigFile {
        version: CONFIG_VERSION,
        app_version: env!("CARGO_PKG_VERSION").into(),
        exported_at: None,
        settings: clean,
    };
    let json = serde_json::to_vec_pretty(&file).map_err(|e| format!("无法序列化设置：{e}"))?;
    write_json(path, &json)
}

/// Exports portable settings. Login startup is local state and is omitted.
pub fn export(prefs: &Prefs, path: &Path) -> Result<(), String> {
    let mut clean = prefs.clone();
    clean.auto_start = false;
    clean.sanitize();
    let file = ConfigFile {
        version: CONFIG_VERSION,
        app_version: env!("CARGO_PKG_VERSION").into(),
        exported_at: Some(crate::snapshot::now()),
        settings: clean,
    };
    let json = serde_json::to_vec_pretty(&file).map_err(|e| format!("无法序列化设置：{e}"))?;
    write_json(path, &json)
}

pub fn import(path: &Path) -> Result<Prefs, String> {
    let bytes = read_config(path)?.ok_or("设置文件不存在")?;
    let file: ConfigFile =
        serde_json::from_slice(&bytes).map_err(|e| format!("无法解析设置文件：{e}"))?;
    if file.version == 0 || file.version > CONFIG_VERSION {
        return Err(format!(
            "设置文件版本 {} 不受支持（当前版本 {}）",
            file.version, CONFIG_VERSION
        ));
    }
    let mut prefs = file.settings;
    prefs.auto_start = false;
    prefs.sanitize();
    Ok(prefs)
}

fn write_json(path: &Path, json: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("无法创建设置文件夹：{e}"))?;
    }
    crate::snapshot::atomic_write(path, |out| out.write_all(json))
        .map_err(|e| format!("无法保存设置到 {}：{e}", path.display()))
}

/// Tokenized, case-insensitive settings search. Every whitespace-separated
/// term must occur in the haystack; an empty query matches everything.
pub fn matches(query: &str, haystack: &str) -> bool {
    let haystack = haystack.to_lowercase();
    query
        .split_whitespace()
        .map(str::to_lowercase)
        .all(|term| haystack.contains(&term))
}

/// Fonts that are safe to use as the interface family. Symbol/icon fonts are
/// excluded so picking one cannot replace all interface text with glyphs.
pub fn usable_font(name: &str) -> bool {
    const EXCLUDED: [&str; 12] = [
        "Segoe Fluent Icons",
        "Segoe MDL2 Assets",
        "Segoe UI Emoji",
        "Segoe UI Historic",
        "Segoe UI Symbol",
        "Wingdings",
        "Wingdings 2",
        "Wingdings 3",
        "Webdings",
        "Marlett",
        "Symbol",
        "Cambria Math",
    ];
    !name.starts_with('@')
        && !EXCLUDED
            .iter()
            .any(|excluded| name.eq_ignore_ascii_case(excluded))
}

/// Default font first, then installed families in the order reported by
/// DirectWrite.
pub fn font_choices(installed: &[String]) -> Vec<String> {
    let mut choices = vec![DEFAULT_FONT.to_string()];
    for name in installed {
        if name != DEFAULT_FONT && usable_font(name) && !choices.contains(name) {
            choices.push(name.clone());
        }
    }
    choices
}

/// Effective interface font. A saved family that is no longer installed (for
/// example after importing settings from another PC) falls back to the default
/// without discarding the preference, so reinstalling the font restores it.
pub fn resolve_font<'a>(prefs: &'a Prefs, choices: &'a [String]) -> &'a str {
    prefs
        .font
        .as_deref()
        .filter(|family| choices.iter().any(|choice| choice == family))
        .unwrap_or(DEFAULT_FONT)
}

pub fn font_missing(prefs: &Prefs, choices: &[String]) -> bool {
    prefs
        .font
        .as_deref()
        .is_some_and(|family| !choices.iter().any(|choice| choice == family))
}

pub fn auto_start_command_for(exe: &Path) -> String {
    format!("\"{}\" --hidden", exe.display())
}

pub fn auto_start_command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位程序路径：{e}"))?;
    Ok(auto_start_command_for(&exe))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn open_run_key(access: u32) -> Result<HKEY, String> {
    let mut key: HKEY = std::ptr::null_mut();
    let subkey = wide(RUN_KEY);
    let err = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, access, &mut key) };
    if err == ERROR_SUCCESS {
        Ok(key)
    } else {
        Err(format!("无法打开开机启动注册表项（错误码 {err}）"))
    }
}

/// Writes or removes the per-user `Run` entry that launches RAM Atlas hidden.
pub fn set_auto_start(enable: bool) -> Result<(), String> {
    let key = open_run_key(KEY_SET_VALUE)?;
    let value = wide(RUN_VALUE);
    let result = if enable {
        let command = auto_start_command()?;
        let command = wide(&command);
        unsafe {
            RegSetValueExW(
                key,
                value.as_ptr(),
                0,
                REG_SZ,
                command.as_ptr().cast(),
                (command.len() * 2) as u32,
            )
        }
    } else {
        let err = unsafe { RegDeleteValueW(key, value.as_ptr()) };
        if err == ERROR_FILE_NOT_FOUND {
            ERROR_SUCCESS
        } else {
            err
        }
    };
    unsafe { RegCloseKey(key) };
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("无法更新开机启动项（错误码 {result}）"))
    }
}

/// Whether the current executable is registered for login startup.
pub fn auto_start_enabled() -> bool {
    let Ok(expected) = auto_start_command() else {
        return false;
    };
    let Ok(key) = open_run_key(KEY_QUERY_VALUE) else {
        return false;
    };
    let value = wide(RUN_VALUE);
    let mut kind = 0u32;
    let mut size = 0u32;
    let err = unsafe {
        RegQueryValueExW(
            key,
            value.as_ptr(),
            std::ptr::null(),
            &mut kind,
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if err != ERROR_SUCCESS || kind != REG_SZ || size < 2 {
        unsafe { RegCloseKey(key) };
        return false;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    let mut read = size;
    let err = unsafe {
        RegQueryValueExW(
            key,
            value.as_ptr(),
            std::ptr::null(),
            &mut kind,
            buffer.as_mut_ptr().cast(),
            &mut read,
        )
    };
    unsafe { RegCloseKey(key) };
    if err != ERROR_SUCCESS {
        return false;
    }
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end]).eq_ignore_ascii_case(&expected)
}

fn shell_execute(verb: &str, target: &str) -> Result<(), String> {
    let verb = wide(verb);
    let target = wide(target);
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = result as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!("无法打开目标（错误码 {code}）"))
    }
}

pub fn open_url(url: &str) -> Result<(), String> {
    shell_execute("open", url)
}

pub fn open_folder(path: &Path) -> Result<(), String> {
    shell_execute("open", &path.display().to_string())
}

/// Starts a new elevated instance through the UAC prompt. The caller decides
/// whether to exit after this succeeds.
pub fn relaunch_elevated() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("无法定位程序路径：{e}"))?;
    shell_execute("runas", &exe.display().to_string())
        .map_err(|e| format!("{e}；授权可能已被取消"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir() -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ramatlas-prefs-{stamp}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_round_trip_and_missing_fields() {
        let defaults = Prefs::default();
        assert_eq!(defaults.theme, ThemePref::System);
        assert_eq!(defaults.interval, 1);
        assert_eq!(defaults.background_interval, 5);
        assert!(defaults.close_to_tray && defaults.ask_on_close && defaults.notify && defaults.heat);
        assert_eq!(defaults.close_behavior(), CloseBehavior::Ask);
        assert_eq!(defaults.accent_mode, AccentMode::System);
        assert_eq!(defaults.accent_color, accent::DEFAULT_HEX);
        assert_eq!(defaults.font_scale, FontScale::Default);
        assert_eq!(defaults.start_view, View::Processes);
        assert_eq!(defaults.hotkey, Hotkey::Off);

        let dir = temp_dir();
        let path = dir.join("settings.json");
        save_to(&path, &defaults).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.theme, defaults.theme);
        assert_eq!(loaded.interval, defaults.interval);
        assert_eq!(loaded.background_interval, defaults.background_interval);
        assert_eq!(loaded.start_view, View::Processes);
        assert!(!loaded.auto_start);

        let legacy = r#"{"version":1,"settings":{"theme":"dark","interval":5}}"#;
        fs::write(&path, legacy).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.theme, ThemePref::Dark);
        assert_eq!(loaded.interval, 5);
        assert_eq!(loaded.background_interval, DEFAULT_BACKGROUND_INTERVAL);
        assert!(loaded.close_to_tray);
        assert!(loaded.ask_on_close);
        assert_eq!(loaded.close_behavior(), CloseBehavior::Ask);
        assert_eq!(loaded.accent_mode, AccentMode::System);
        assert_eq!(loaded.accent_color, accent::DEFAULT_HEX);
        assert_eq!(loaded.font_scale, FontScale::Default);
        assert_eq!(loaded.start_view, View::Processes);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn close_behavior_remembers_hide_or_exit() {
        let mut prefs = Prefs::default();
        prefs.set_close_behavior(CloseBehavior::Hide);
        assert!(!prefs.ask_on_close);
        assert!(prefs.close_to_tray);
        assert_eq!(prefs.close_behavior(), CloseBehavior::Hide);

        prefs.set_close_behavior(CloseBehavior::Exit);
        assert!(!prefs.ask_on_close);
        assert!(!prefs.close_to_tray);
        assert_eq!(prefs.close_behavior(), CloseBehavior::Exit);

        prefs.set_close_behavior(CloseBehavior::Ask);
        assert!(prefs.ask_on_close);
        assert_eq!(prefs.close_behavior(), CloseBehavior::Ask);
        assert_eq!(CloseBehavior::Ask.label(), "每次询问");
        assert_eq!(CloseBehavior::Hide.label(), "隐藏到托盘");
        assert_eq!(CloseBehavior::Exit.label(), "退出程序");
    }

    #[test]
    fn custom_accent_round_trips_and_sanitizes() {
        let mut prefs = Prefs::default();
        prefs.accent_mode = AccentMode::Custom;
        prefs.accent_color = "#7c5cfc".into();
        prefs.sanitize();
        assert_eq!(prefs.accent_color, "#7C5CFC");
        assert_eq!(prefs.accent_base(), 0x7C5CFC);

        let dir = temp_dir();
        let path = dir.join("settings.json");
        save_to(&path, &prefs).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.accent_mode, AccentMode::Custom);
        assert_eq!(loaded.accent_color, "#7C5CFC");
        let _ = fs::remove_dir_all(dir);

        prefs.accent_color = "not-a-color".into();
        prefs.sanitize();
        assert_eq!(prefs.accent_color, accent::DEFAULT_HEX);
        prefs.accent_mode = AccentMode::System;
        assert_eq!(prefs.accent_base(), accent::system());
    }

    #[test]
    fn font_scale_persists_and_has_choices() {
        assert_eq!(FontScale::default(), FontScale::Default);
        assert_eq!(FontScale::Small.percent(), 90);
        assert_eq!(FontScale::Default.percent(), 100);
        assert_eq!(FontScale::Large.percent(), 110);
        assert_eq!(FontScale::ExtraLarge.percent(), 125);
        assert_eq!(FontScale::ExtraLarge.label(), "特大");
        assert_eq!(FontScale::CHOICES.len(), 4);

        let mut prefs = Prefs::default();
        prefs.font_scale = FontScale::ExtraLarge;
        let dir = temp_dir();
        let path = dir.join("settings.json");
        save_to(&path, &prefs).unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.font_scale, FontScale::ExtraLarge);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn sanitizes_invalid_preferences() {
        let mut prefs = Prefs::default();
        prefs.interval = 7;
        prefs.background_interval = 0;
        prefs.font = Some("  ".into());
        prefs.sanitize();
        assert_eq!(prefs.interval, DEFAULT_INTERVAL);
        assert_eq!(prefs.background_interval, DEFAULT_BACKGROUND_INTERVAL);
        assert_eq!(prefs.font, None);
        prefs.font = Some("Segoe UI".into());
        prefs.sanitize();
        assert_eq!(prefs.font.as_deref(), Some("Segoe UI"));
        prefs.font = Some(DEFAULT_FONT.into());
        prefs.sanitize();
        assert_eq!(prefs.font, None);
    }

    #[test]
    fn corrupt_future_and_large_files_are_rejected() {
        let dir = temp_dir();
        let path = dir.join("settings.json");
        fs::write(&path, b"{not json").unwrap();
        let err = load_from(&path).unwrap_err();
        assert!(err.contains("无法解析"), "{err}");
        assert!(!path.exists(), "corrupt file should be moved aside");
        let backups = fs::read_dir(&dir).unwrap().count();
        assert_eq!(backups, 1);

        fs::write(&path, r#"{"version":99,"settings":{}}"#).unwrap();
        assert!(load_from(&path).unwrap_err().contains("不受支持"));
        fs::write(&path, vec![b' '; (MAX_CONFIG_BYTES + 1) as usize]).unwrap();
        assert!(load_from(&path).unwrap_err().contains("过大"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn future_config_survives_autosave_until_explicit_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let original = br#"{"version":99,"settings":{"theme":"future"}}"#;
        fs::write(&path, original).unwrap();
        assert!(load_from(&path).unwrap_err().contains("不受支持"));
        assert!(save_to(&path, &Prefs::default()).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        reset_file(&path).unwrap();
        assert!(load_from(&path).is_ok());
        assert!(fs::read_dir(dir.path()).unwrap().flatten().any(|e|
            e.path() != path && fs::read(e.path()).unwrap() == original
        ));
    }

    #[test]
    fn export_omits_auto_start_and_import_validates() {
        let dir = temp_dir();
        let path = dir.join("export.json");
        let mut prefs = Prefs::default();
        prefs.auto_start = true;
        prefs.theme = ThemePref::Dark;
        prefs.font = Some("Segoe UI".into());
        prefs.hide_system = true;
        export(&prefs, &path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("auto_start"));
        let imported = import(&path).unwrap();
        assert!(!imported.auto_start);
        assert_eq!(imported.theme, ThemePref::Dark);
        assert_eq!(imported.font.as_deref(), Some("Segoe UI"));
        assert!(imported.hide_system);
        assert!(import(&dir.join("missing.json")).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn search_is_tokenized_and_case_insensitive() {
        assert!(matches("", "anything"));
        assert!(matches("tray 托盘", "系统托盘 tray settings"));
        assert!(!matches("tray 字体", "系统托盘 tray settings"));
        assert!(matches("FONT", "界面字体 font"));
    }

    #[test]
    fn font_choices_filter_symbols_and_keep_default_first() {
        let installed = vec![
            "Segoe UI".to_string(),
            "Segoe Fluent Icons".to_string(),
            "Microsoft YaHei UI".to_string(),
            "SimSun".to_string(),
            "Wingdings".to_string(),
            "@SimSun".to_string(),
        ];
        assert_eq!(
            font_choices(&installed),
            ["Microsoft YaHei UI", "Segoe UI", "SimSun"]
        );
    }

    #[test]
    fn saved_font_falls_back_when_missing() {
        let choices = vec![
            DEFAULT_FONT.to_string(),
            "Segoe UI".to_string(),
            "SimSun".to_string(),
        ];
        let mut prefs = Prefs::default();
        prefs.font = Some("Segoe UI".into());
        assert_eq!(resolve_font(&prefs, &choices), "Segoe UI");
        assert!(!font_missing(&prefs, &choices));

        prefs.font = Some("Missing Font".into());
        assert_eq!(resolve_font(&prefs, &choices), DEFAULT_FONT);
        assert!(font_missing(&prefs, &choices));
    }

    #[test]
    fn autostart_command_quotes_paths_with_spaces() {
        let command = auto_start_command_for(Path::new(r"C:\Program Files\RAM Atlas\ramatlas.exe"));
        assert_eq!(
            command,
            r#""C:\Program Files\RAM Atlas\ramatlas.exe" --hidden"#
        );
    }

    #[test]
    fn hotkey_presets_have_distinct_labels_and_registration() {
        assert_eq!(Hotkey::Off.registration(), None);
        assert!(Hotkey::CtrlAltR.registration().is_some());
        assert!(Hotkey::CtrlAltSpace.registration().is_some());
        assert_ne!(
            Hotkey::CtrlAltR.registration(),
            Hotkey::CtrlAltSpace.registration()
        );
        assert_eq!(Hotkey::CtrlAltR.label(), "Ctrl+Alt+R");
        assert_eq!(Hotkey::CtrlAltSpace.label(), "Ctrl+Alt+Space");
        assert_eq!(Hotkey::default(), Hotkey::Off);
    }
}
