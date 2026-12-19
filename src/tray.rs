//! The GPUI window stays on the foreground thread. A hidden Win32 window on
//! a dedicated thread owns the notification-area icon, its popup menu and
//! balloon notices. Blocking shell calls stay off the UI thread; the two
//! threads exchange commands, a status snapshot and the latest notice.
use crate::prefs::Hotkey;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::VecDeque,
    ptr::{null, null_mut, without_provenance},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey},
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_ERROR, NIIF_INFO,
                NIIF_NOSOUND, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
                NIN_BALLOONUSERCLICK, NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, ChangeWindowMessageFilterEx, CreatePopupMenu, CreateWindowExW,
                DefWindowProcW, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos,
                GetMessageW, GetSystemMetrics, HICON, HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG,
                ICON_SMALL, IMAGE_ICON, IsIconic, IsWindowVisible, KillTimer, LR_SHARED,
                LoadImageW, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, MSGFLT_ALLOW, PostMessageW,
                PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SM_CXSMICON, SW_HIDE,
                SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageW,
                SetForegroundWindow, SetMenuDefaultItem, SetTimer, SetWindowPos, ShowWindow,
                TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
                TranslateMessage, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_NULL,
                WM_SETICON, WM_TIMER, WNDCLASSEXW,
            },
        },
    },
    core::{PCWSTR, w},
};

fn hwnd(w: &gpui_kit::Window) -> Option<HWND> {
    match HasWindowHandle::window_handle(w).ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
        _ => None,
    }
}

// build.rs embeds the group icon at resource ID 1. Shared icons are owned
// by Windows and can be retained for the lifetime of both windows.
fn resource_icon(size: i32) -> HICON {
    unsafe {
        LoadImageW(
            GetModuleHandleW(null()),
            without_provenance(1),
            IMAGE_ICON,
            size,
            size,
            LR_SHARED,
        )
    }
}

pub fn icon(w: &gpui_kit::Window) {
    let Some(hwnd) = hwnd(w) else { return };
    for (kind, size) in [(ICON_SMALL, 16.), (ICON_BIG, 32.)] {
        let image = resource_icon((size * w.scale_factor()).round() as i32);
        if !image.is_null() {
            unsafe { SendMessageW(hwnd, WM_SETICON, kind as WPARAM, image as LPARAM) };
        }
    }
}

pub fn topmost(w: &gpui_kit::Window, enable: bool) {
    let Some(hwnd) = hwnd(w) else { return };
    let after = if enable { HWND_TOPMOST } else { HWND_NOTOPMOST };
    unsafe {
        SetWindowPos(
            hwnd,
            after,
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        );
    }
}

/// Whether the main window is currently shown and not minimized. Unlike
/// GPUI's cached visibility this reflects the native state immediately after
/// `ShowWindow`/`SW_MINIMIZE`, so menu labels stay accurate.
pub fn shown(w: &gpui_kit::Window) -> bool {
    hwnd(w).is_some_and(|hwnd| unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 })
}

pub fn visible(w: &gpui_kit::Window, show: bool) {
    let Some(hwnd) = hwnd(w) else { return };
    unsafe {
        if show {
            // SW_RESTORE on an already-maximized window would unmaximize it.
            let mode = if IsIconic(hwnd) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            };
            ShowWindow(hwnd, mode);
            SetForegroundWindow(hwnd);
        } else {
            ShowWindow(hwnd, SW_HIDE);
        }
    }
}

const ICON_ID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 1;
const WM_TRAY_SYNC: u32 = WM_APP + 2;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
const RETRY_TIMER: usize = 1;
const RETRY_MS: u32 = 2000;
const HOTKEY_ID: i32 = 1;
const CLASS: PCWSTR = w!("Ramatlas.Tray.Host");

const ID_SHOW: u32 = 1;
const ID_HIDE: u32 = 2;
const ID_REFRESH: u32 = 3;
const ID_PAUSE: u32 = 4;
const ID_CLEAN: u32 = 5;
const ID_TIMER: u32 = 6;
const ID_EXIT: u32 = 7;

const TIP: &str = "YukiLume · 内存分析器";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    Hide,
    Toggle,
    Refresh,
    TogglePause,
    Interval(u64),
    Clean,
    Timer,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyState {
    Pending,
    Off,
    Active,
    Failed,
}

impl HotkeyState {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Off,
            2 => Self::Active,
            3 => Self::Failed,
            _ => Self::Pending,
        }
    }

    fn as_u8(self) -> u8 {
        match self {
            Self::Pending => 0,
            Self::Off => 1,
            Self::Active => 2,
            Self::Failed => 3,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub level: NoticeLevel,
}

impl Notice {
    fn new(title: impl Into<String>, body: impl Into<String>, level: NoticeLevel) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
            level,
        }
    }

    pub fn info(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::new(title, body, NoticeLevel::Info)
    }

    pub fn warning(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::new(title, body, NoticeLevel::Warning)
    }

    pub fn error(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::new(title, body, NoticeLevel::Error)
    }
}

/// A snapshot rendered by the tray thread. It is updated whenever the main
/// window state, sampling state or timer changes, so the context menu and
/// tooltip never show stale labels or offer actions that would do nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayStatus {
    pub shown: bool,
    pub offline: bool,
    pub busy: bool,
    pub heavy: bool,
    pub paused: bool,
    pub timer: Option<u64>,
    pub hotkey: Hotkey,
    pub tip: String,
    pub dots: bool,
    pub percent: Option<u8>,
    pub interval: u64,
}

impl Default for TrayStatus {
    fn default() -> Self {
        Self {
            shown: true,
            offline: false,
            busy: false,
            heavy: false,
            paused: false,
            timer: None,
            hotkey: Hotkey::Off,
            tip: TIP.into(),
            dots: false,
            percent: None,
            interval: 0,
        }
    }
}

impl TrayStatus {
    fn can_refresh(&self) -> bool {
        !self.offline && !(self.busy && self.heavy)
    }

    fn can_pause(&self) -> bool {
        !self.offline && (!self.heavy || self.paused)
    }

    fn can_clean(&self) -> bool {
        !self.offline
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MenuEntry {
    Item {
        id: u32,
        label: String,
        enabled: bool,
    },
    Separator,
}

fn item(id: u32, label: impl Into<String>, enabled: bool) -> MenuEntry {
    MenuEntry::Item {
        id,
        label: label.into(),
        enabled,
    }
}

/// Builds the context menu from a status snapshot. Kept free of Win32 calls
/// so the labels, ordering and enabled states can be unit tested.
fn menu_entries(status: &TrayStatus) -> Vec<MenuEntry> {
    let mut entries = Vec::with_capacity(9);
    entries.push(if status.shown {
        item(ID_HIDE, "隐藏主窗口", true)
    } else {
        item(ID_SHOW, "显示主窗口", true)
    });
    entries.push(item(
        ID_REFRESH,
        if status.heavy {
            "重新扫描当前视图"
        } else {
            "刷新系统数据"
        },
        status.can_refresh(),
    ));
    entries.push(item(
        ID_PAUSE,
        if status.paused {
            "恢复实时采样"
        } else {
            "暂停实时采样"
        },
        status.can_pause(),
    ));
    entries.push(MenuEntry::Separator);
    entries.push(item(ID_CLEAN, "内存清理…", status.can_clean()));
    entries.push(item(
        ID_TIMER,
        match status.timer {
            Some(seconds) => format!("定时清理 · 下次 {:02}:{:02}", seconds / 60, seconds % 60),
            None => "定时清理…".into(),
        },
        status.can_clean(),
    ));
    entries.push(MenuEntry::Separator);
    if status.interval > 0 && !status.offline {
        entries.push(item(0, status.tip.replace('\n', "  "), false));
        for t in [1, 2, 5, 10, 30] {
            let mark = if t == status.interval { "✓" } else { "  " };
            entries.push(item(
                100 + t as u32,
                format!("{mark}   前台采样  ·  {t} 秒"),
                true,
            ));
        }
        entries.push(MenuEntry::Separator);
    }
    entries.push(item(ID_EXIT, "退出 YukiLume", true));
    entries
}

fn default_item(status: &TrayStatus) -> u32 {
    if status.shown { ID_HIDE } else { ID_SHOW }
}

fn action_for(cmd: u32) -> Option<TrayAction> {
    Some(match cmd {
        ID_SHOW => TrayAction::Show,
        ID_HIDE => TrayAction::Hide,
        ID_REFRESH => TrayAction::Refresh,
        ID_PAUSE => TrayAction::TogglePause,
        ID_CLEAN => TrayAction::Clean,
        ID_TIMER => TrayAction::Timer,
        101 | 102 | 105 | 110 | 130 => TrayAction::Interval(u64::from(cmd - 100)),
        ID_EXIT => TrayAction::Exit,
        _ => return None,
    })
}

/// Tooltip text for the notification-area icon. It stays well below the
/// 128 UTF-16 code units the shell accepts.
pub fn tooltip(offline: bool, paused: bool, total: u64, available: u64) -> String {
    if total == 0 {
        return TIP.into();
    }
    let percent = crate::native_icons::percentage(total, available).unwrap_or_default();
    let free = crate::model::size(available);
    if offline {
        format!("YukiLume · 只读快照 · 已用 {percent:.0}% · 可用 {free}")
    } else if paused {
        format!("YukiLume · 已暂停 · 已用 {percent:.0}% · 可用 {free}")
    } else {
        format!("YukiLume · 已用 {percent:.0}% · 可用 {free}")
    }
}

type Actions = Arc<Mutex<VecDeque<TrayAction>>>;

#[derive(Default)]
struct Shared {
    status: TrayStatus,
    notice: Option<Notice>,
}

type State = Arc<Mutex<Shared>>;

struct Host {
    actions: Actions,
    state: State,
    icon: RefCell<NOTIFYICONDATAW>,
    meter: RefCell<Option<((u8, bool, i32), crate::native_icons::OwnedIcon)>>,
    installed: Arc<AtomicBool>,
    hotkey: Cell<Option<Hotkey>>,
    hotkey_state: Arc<AtomicU8>,
    taskbar_created: u32,
}

thread_local! {
    // Each message thread owns one window and all its Shell data.
    static HOST: OnceCell<Host> = const { OnceCell::new() };
}

impl Host {
    fn announce(&self, action: TrayAction) {
        if let Ok(mut actions) = self.actions.lock() {
            actions.push_back(action);
        }
    }

    fn install(&self) -> bool {
        // Refresh the tooltip before adding so a retry or Explorer restart
        // never resurrects an outdated tip.
        let icon = {
            let mut stored = self.icon.borrow_mut();
            if let Ok(shared) = self.state.lock() {
                set_text(&mut stored.szTip, &shared.status.tip);
                self.update_icon(&mut stored, shared.status.percent, shared.status.dots);
            }
            *stored
        };
        let ok = unsafe {
            if icon.hIcon.is_null() || Shell_NotifyIconW(NIM_ADD, &icon) == 0 {
                false
            } else {
                let mut version = icon;
                version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                if Shell_NotifyIconW(NIM_SETVERSION, &version) == 0 {
                    Shell_NotifyIconW(NIM_DELETE, &icon);
                    false
                } else {
                    true
                }
            }
        };
        self.installed.store(ok, Ordering::Release);
        ok
    }

    fn reinstall(&self) {
        let icon = *self.icon.borrow();
        unsafe {
            KillTimer(icon.hWnd, RETRY_TIMER);
            Shell_NotifyIconW(NIM_DELETE, &icon);
        }
        if !self.install() {
            // Explorer may still be initializing when it broadcasts.
            unsafe { SetTimer(icon.hWnd, RETRY_TIMER, RETRY_MS, None) };
        }
    }

    /// Registers or releases the global show/hide chord. A failed registration
    /// is retried on the next status sync (the settings page offers a retry).
    fn apply_hotkey(&self, wanted: Hotkey) {
        if self.hotkey.get() == Some(wanted) {
            return;
        }
        let hwnd = self.icon.borrow().hWnd;
        if self.hotkey.take().is_some() {
            unsafe { UnregisterHotKey(hwnd, HOTKEY_ID) };
        }
        match wanted.registration() {
            None => {
                self.hotkey_state
                    .store(HotkeyState::Off.as_u8(), Ordering::Release);
            }
            Some((modifiers, key)) => {
                let ok = unsafe { RegisterHotKey(hwnd, HOTKEY_ID, modifiers, key) } != 0;
                if ok {
                    self.hotkey.set(Some(wanted));
                    self.hotkey_state
                        .store(HotkeyState::Active.as_u8(), Ordering::Release);
                } else {
                    self.hotkey_state
                        .store(HotkeyState::Failed.as_u8(), Ordering::Release);
                }
            }
        }
    }

    fn release_hotkey(&self) {
        if self.hotkey.take().is_some() {
            let hwnd = self.icon.borrow().hWnd;
            unsafe { UnregisterHotKey(hwnd, HOTKEY_ID) };
        }
    }

    fn update_icon(&self, stored: &mut NOTIFYICONDATAW, percent: Option<u8>, dots: bool) -> bool {
        let mut meter = self.meter.borrow_mut();
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
        let key = percent.map(|p| (p, dots, size));
        if meter.as_ref().map(|(k, _)| *k) == key {
            return false;
        }
        *meter =
            key.and_then(|k| crate::native_icons::meter(k.0, size, dots).map(|icon| (k, icon)));
        stored.hIcon = meter
            .as_ref()
            .map_or_else(|| resource_icon(size), |(_, icon)| icon.0);
        true
    }
    fn apply_tip(&self, tip: &str, percent: Option<u8>, dots: bool) {
        let update = {
            let mut stored = self.icon.borrow_mut();
            let changed = self.update_icon(&mut stored, percent, dots);
            if !changed && same_text(&stored.szTip, tip) {
                return;
            }
            set_text(&mut stored.szTip, tip);
            let mut update = *stored;
            update.uFlags = NIF_TIP | NIF_SHOWTIP | if changed { NIF_ICON } else { 0 };
            update
        };
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &update) } == 0 {
            self.reinstall();
        }
    }

    fn show_notice(&self, notice: &Notice) {
        let mut icon = *self.icon.borrow();
        set_text(&mut icon.szInfoTitle, &notice.title);
        set_text(&mut icon.szInfo, &notice.body);
        icon.uFlags = NIF_INFO | NIF_SHOWTIP;
        icon.dwInfoFlags = match notice.level {
            NoticeLevel::Info => NIIF_INFO | NIIF_NOSOUND,
            NoticeLevel::Warning => NIIF_WARNING | NIIF_NOSOUND,
            NoticeLevel::Error => NIIF_ERROR,
        };
        // A zero timeout lets Windows use the user's notification duration.
        icon.Anonymous.uTimeout = 0;
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &icon) };
    }

    fn sync(&self) {
        let (status, notice) = match self.state.lock() {
            Ok(mut shared) => (shared.status.clone(), shared.notice.take()),
            Err(_) => return,
        };
        // The global hotkey does not depend on the notification-area icon.
        self.apply_hotkey(status.hotkey);
        if !self.installed.load(Ordering::Acquire) {
            return;
        }
        self.apply_tip(&status.tip, status.percent, status.dots);
        if let Some(notice) = notice {
            self.show_notice(&notice);
        }
    }

    fn command(&self, hwnd: HWND, event: u32, position: WPARAM) {
        let action = match event {
            NIN_SELECT | NIN_KEYSELECT => Some(TrayAction::Show),
            NIN_BALLOONUSERCLICK => Some(TrayAction::Show),
            WM_CONTEXTMENU => menu(hwnd, position, &self.state),
            _ => None,
        };
        if let Some(action) = action {
            self.announce(action);
        }
    }
}

/// Version 4 supplies the activation point in `wParam`. Fall back to the
/// cursor if a shell implementation omits it for a keyboard-opened menu.
fn anchor(position: WPARAM) -> (i32, i32) {
    let x = position as i16 as i32;
    let y = (position >> 16) as i16 as i32;
    if x == 0 && y == 0 {
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) } != 0 {
            return (point.x, point.y);
        }
    }
    (x, y)
}

fn menu(hwnd: HWND, position: WPARAM, state: &State) -> Option<TrayAction> {
    let status = state.lock().ok()?.status.clone();
    let entries = menu_entries(&status);
    let default = default_item(&status);
    let (x, y) = anchor(position);
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        for entry in entries {
            match entry {
                MenuEntry::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                MenuEntry::Item { id, label, enabled } => {
                    let text = wide(&label);
                    let flags = MF_STRING | if enabled { 0 } else { MF_GRAYED };
                    AppendMenuW(menu, flags, id as usize, text.as_ptr());
                }
            }
        }
        let _ = SetMenuDefaultItem(menu, default, 0);
        SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            x,
            y,
            0,
            hwnd,
            null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        action_for(cmd as u32)
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    HOST.with(|cell| unsafe {
        if let Some(host) = cell.get() {
            match msg {
                WM_TRAY => {
                    host.command(hwnd, lparam as u32 & 0xffff, wparam);
                    return 0;
                }
                WM_TRAY_SYNC => {
                    host.sync();
                    return 0;
                }
                WM_DESTROY => {
                    host.release_hotkey();
                    let icon = *host.icon.borrow();
                    Shell_NotifyIconW(NIM_DELETE, &icon);
                    host.installed.store(false, Ordering::Release);
                    PostQuitMessage(0);
                    return 0;
                }
                WM_HOTKEY if wparam == HOTKEY_ID as usize => {
                    host.announce(TrayAction::Toggle);
                    return 0;
                }
                _ if (host.taskbar_created != 0 && msg == host.taskbar_created)
                    || (msg == WM_TIMER && wparam == RETRY_TIMER) =>
                {
                    host.reinstall();
                    return 0;
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    })
}

/// Releases the icon and shared state on every exit path of the tray thread,
/// including a panic or a `GetMessageW` failure.
struct Cleanup {
    hwnd: HWND,
    installed: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        self.installed.store(false, Ordering::Release);
        unsafe { UnregisterHotKey(self.hwnd, HOTKEY_ID) };
        let icon = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: ICON_ID,
            ..Default::default()
        };
        unsafe { Shell_NotifyIconW(NIM_DELETE, &icon) };
    }
}

fn run(
    actions: Actions,
    state: State,
    installed: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    hotkey_state: Arc<AtomicU8>,
    ready: mpsc::Sender<usize>,
) {
    let hinst = unsafe { GetModuleHandleW(null()) };
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        lpszClassName: CLASS,
        ..Default::default()
    };
    // Keep a hidden top-level window so Explorer's broadcast reaches us.
    let hwnd = unsafe {
        RegisterClassExW(&class);
        CreateWindowExW(
            0,
            CLASS,
            w!("YukiLume Tray"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            hinst,
            null_mut(),
        )
    };
    if hwnd.is_null() {
        return;
    }
    alive.store(true, Ordering::Release);
    let _cleanup = Cleanup {
        hwnd,
        installed: installed.clone(),
        alive,
    };
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    if taskbar_created != 0 {
        // An elevated process would otherwise miss Explorer's broadcast.
        unsafe { ChangeWindowMessageFilterEx(hwnd, taskbar_created, MSGFLT_ALLOW, null_mut()) };
    }
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: WM_TRAY,
        hIcon: resource_icon(unsafe { GetSystemMetrics(SM_CXSMICON) }),
        ..Default::default()
    };
    set_text(&mut icon.szTip, TIP);
    HOST.with(|cell| {
        let _ = cell.set(Host {
            actions,
            state,
            icon: RefCell::new(icon),
            meter: RefCell::new(None),
            installed: installed.clone(),
            hotkey: Cell::new(None),
            hotkey_state,
            taskbar_created,
        });
    });
    if ready.send(hwnd as usize).is_err() {
        unsafe { DestroyWindow(hwnd) };
        return;
    }
    // Installing talks to Explorer and can block for seconds when the shell
    // is busy, so it runs after the UI thread has been released.
    let ok = HOST.with(|cell| cell.get().is_some_and(Host::install));
    if !ok {
        unsafe { SetTimer(hwnd, RETRY_TIMER, RETRY_MS, None) };
    }
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

pub struct Tray {
    // Opaque window ID used only to post the shutdown request across threads.
    hwnd: usize,
    actions: Actions,
    state: State,
    installed: Arc<AtomicBool>,
    alive: Arc<AtomicBool>,
    hotkey_state: Arc<AtomicU8>,
    join: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn spawn() -> Option<Self> {
        let actions = Actions::default();
        let state = State::default();
        let installed = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(AtomicBool::new(false));
        let hotkey_state = Arc::new(AtomicU8::new(HotkeyState::Pending.as_u8()));
        let (tx, rx) = mpsc::channel();
        let thread_actions = actions.clone();
        let thread_state = state.clone();
        let thread_installed = installed.clone();
        let thread_alive = alive.clone();
        let thread_hotkey = hotkey_state.clone();
        let join = thread::Builder::new()
            .name("atlas-tray".into())
            .spawn(move || {
                run(
                    thread_actions,
                    thread_state,
                    thread_installed,
                    thread_alive,
                    thread_hotkey,
                    tx,
                )
            })
            .ok()?;
        // Wait only for the local hidden window. Icon installation and retries
        // happen on the tray thread so a slow Explorer cannot stall startup.
        let hwnd = rx.recv().ok()?;
        Some(Self {
            hwnd,
            actions,
            state,
            installed,
            alive,
            hotkey_state,
            join: Some(join),
        })
    }

    /// The thread is still pumping messages. A dead thread cannot recover.
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    /// The icon is installed and Explorer is accepting updates.
    pub fn available(&self) -> bool {
        self.is_alive() && self.installed.load(Ordering::Acquire)
    }

    pub fn hotkey_state(&self) -> HotkeyState {
        HotkeyState::from_u8(self.hotkey_state.load(Ordering::Acquire))
    }

    /// Asks the tray thread to run its sync step again, e.g. to retry a
    /// global hotkey that was temporarily occupied by another program.
    pub fn resync(&self) {
        self.post_sync();
    }

    pub fn set_status(&self, status: TrayStatus) {
        let changed = match self.state.lock() {
            Ok(mut shared) if shared.status != status => {
                shared.status = status;
                true
            }
            _ => false,
        };
        if changed {
            self.post_sync();
        }
    }

    pub fn notify(&self, notice: Notice) {
        if !self.available() {
            return;
        }
        if let Ok(mut shared) = self.state.lock() {
            shared.notice = Some(notice);
        }
        self.post_sync();
    }

    fn post_sync(&self) {
        if self.is_alive() {
            unsafe { PostMessageW(self.hwnd as HWND, WM_TRAY_SYNC, 0, 0) };
        }
    }

    pub fn take(&self) -> Vec<TrayAction> {
        self.actions
            .lock()
            .map(|mut q| q.drain(..).collect())
            .unwrap_or_default()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if let Some(join) = self.join.take() {
            if !join.is_finished() {
                unsafe { PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0) };
            }
            // A stuck shell callback or an open popup menu must not hang
            // application exit; detach the thread after a short grace period.
            let start = Instant::now();
            while !join.is_finished() && start.elapsed() < Duration::from_millis(500) {
                thread::sleep(Duration::from_millis(10));
            }
            if join.is_finished() {
                let _ = join.join();
            }
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Copies as much of `text` as fits while reserving a terminating NUL, and
/// clears any bytes left over from a previous, longer value.
fn set_text(slot: &mut [u16], text: &str) {
    let mut n = 0;
    for unit in text.encode_utf16() {
        if n + 1 >= slot.len() {
            break;
        }
        slot[n] = unit;
        n += 1;
    }
    slot[n..].fill(0);
}

fn same_text(slot: &[u16], text: &str) -> bool {
    let mut expected = text.encode_utf16();
    for &unit in slot {
        match expected.next() {
            Some(want) if want == unit => {}
            None if unit == 0 => return true,
            _ => return false,
        }
    }
    expected.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[MenuEntry]) -> Vec<Option<(&str, bool)>> {
        entries
            .iter()
            .map(|entry| match entry {
                MenuEntry::Item { label, enabled, .. } => Some((label.as_str(), *enabled)),
                MenuEntry::Separator => None,
            })
            .collect()
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop and Explorer"]
    fn tray_meter_switches_on_a_live_shell() {
        let tray = Tray::spawn().expect("tray thread");
        let start = Instant::now();
        while !tray.available() && start.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(30));
        }
        assert!(tray.available());
        for (dots, percent) in [
            (true, Some(7)),
            (true, Some(78)),
            (true, Some(100)),
            (false, Some(100)),
            (false, None),
        ] {
            tray.set_status(TrayStatus {
                dots,
                percent,
                ..Default::default()
            });
            thread::sleep(Duration::from_millis(75));
            assert!(tray.available());
        }
    }

    #[test]
    fn menu_reports_live_state() {
        let status = TrayStatus::default();
        let entries = menu_entries(&status);
        assert_eq!(
            labels(&entries),
            [
                Some(("隐藏主窗口", true)),
                Some(("刷新系统数据", true)),
                Some(("暂停实时采样", true)),
                None,
                Some(("内存清理…", true)),
                Some(("定时清理…", true)),
                None,
                Some(("退出 YukiLume", true)),
            ]
        );
        assert_eq!(default_item(&status), ID_HIDE);
    }

    #[test]
    fn menu_reflects_hidden_and_paused_state() {
        let status = TrayStatus {
            shown: false,
            paused: true,
            timer: Some(754),
            ..Default::default()
        };
        let entries = menu_entries(&status);
        assert_eq!(
            labels(&entries),
            [
                Some(("显示主窗口", true)),
                Some(("刷新系统数据", true)),
                Some(("恢复实时采样", true)),
                None,
                Some(("内存清理…", true)),
                Some(("定时清理 · 下次 12:34", true)),
                None,
                Some(("退出 YukiLume", true)),
            ]
        );
        assert_eq!(default_item(&status), ID_SHOW);
    }

    #[test]
    fn menu_disables_actions_that_cannot_run() {
        let offline = TrayStatus {
            offline: true,
            paused: true,
            ..Default::default()
        };
        assert_eq!(
            labels(&menu_entries(&offline))[1..6],
            [
                Some(("刷新系统数据", false)),
                Some(("恢复实时采样", false)),
                None,
                Some(("内存清理…", false)),
                Some(("定时清理…", false)),
            ]
        );

        let scanning = TrayStatus {
            heavy: true,
            busy: true,
            ..Default::default()
        };
        assert_eq!(
            labels(&menu_entries(&scanning))[1..3],
            [
                Some(("重新扫描当前视图", false)),
                Some(("暂停实时采样", false)),
            ]
        );

        // A paused heavy view can still be resumed, matching the toolbar.
        let paused_scan = TrayStatus {
            heavy: true,
            paused: true,
            ..Default::default()
        };
        assert_eq!(
            labels(&menu_entries(&paused_scan))[2],
            Some(("恢复实时采样", true))
        );
    }

    #[test]
    fn menu_commands_map_to_actions() {
        assert_eq!(action_for(ID_SHOW), Some(TrayAction::Show));
        assert_eq!(action_for(ID_HIDE), Some(TrayAction::Hide));
        assert_eq!(action_for(ID_REFRESH), Some(TrayAction::Refresh));
        assert_eq!(action_for(ID_PAUSE), Some(TrayAction::TogglePause));
        assert_eq!(action_for(ID_CLEAN), Some(TrayAction::Clean));
        assert_eq!(action_for(ID_TIMER), Some(TrayAction::Timer));
        assert_eq!(action_for(ID_EXIT), Some(TrayAction::Exit));
        assert_eq!(action_for(0), None);
        assert_eq!(action_for(99), None);
    }

    #[test]
    fn tooltip_describes_memory_and_mode() {
        let gib = 1024 * 1024 * 1024;
        let total = 16 * gib;
        let available = 4 * gib;
        assert_eq!(
            tooltip(false, false, total, available),
            "YukiLume · 已用 75% · 可用 4.00 GiB"
        );
        assert_eq!(
            tooltip(false, true, total, available),
            "YukiLume · 已暂停 · 已用 75% · 可用 4.00 GiB"
        );
        assert_eq!(
            tooltip(true, false, total, available),
            "YukiLume · 只读快照 · 已用 75% · 可用 4.00 GiB"
        );
        assert_eq!(tooltip(false, false, 0, 0), TIP);
        assert!(tooltip(true, true, total, total).len() < 128);
    }

    #[test]
    fn notices_expose_their_level() {
        assert_eq!(Notice::info("a", "b").level, NoticeLevel::Info);
        assert_eq!(Notice::warning("a", "b").level, NoticeLevel::Warning);
        assert_eq!(Notice::error("a", "b").level, NoticeLevel::Error);
    }

    #[test]
    fn text_slots_truncate_clear_and_compare() {
        let mut slot = [0u16; 16];
        set_text(&mut slot, "YukiLume");
        assert_eq!(&slot[..10], &[89, 117, 107, 105, 76, 117, 109, 101, 0, 0]);
        assert!(same_text(&slot, "YukiLume"));
        set_text(&mut slot, "RAM");
        assert_eq!(&slot[..10], &[82, 65, 77, 0, 0, 0, 0, 0, 0, 0]);
        assert!(same_text(&slot, "RAM"));
        assert!(!same_text(&slot, "YukiLume"));
        let long = "a".repeat(200);
        set_text(&mut slot, &long);
        assert_eq!(
            &slot[..16],
            &[
                97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 97, 0
            ]
        );
        assert!(same_text(&slot, &"a".repeat(15)));
        assert_eq!(wide("退出").last(), Some(&0));
    }
}

pub fn mini_alpha(w: &gpui_kit::Window, value: u8) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    let Some(h) = hwnd(w) else { return false };
    unsafe {
        let style = GetWindowLongW(h, GWL_EXSTYLE);
        if value == 100 {
            SetWindowLongW(h, GWL_EXSTYLE, style & !(WS_EX_LAYERED as i32));
            return true;
        }
        SetWindowLongW(h, GWL_EXSTYLE, style | WS_EX_LAYERED as i32);
        if SetLayeredWindowAttributes(h, 0, ((value as u32 * 255) / 100) as u8, LWA_ALPHA) == 0 {
            SetWindowLongW(h, GWL_EXSTYLE, style);
            return false;
        }
    }
    true
}
pub fn snap_mini(w: &gpui_kit::Window) {
    use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};
    let Some(h) = hwnd(w) else { return };
    unsafe {
        let mut rect = std::mem::zeroed();
        let mut monitor = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if IsIconic(h) != 0
            || IsZoomed(h) != 0
            || GetWindowRect(h, &mut rect) == 0
            || GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut monitor) == 0
        {
            return;
        }
        let area = monitor.rcWork;
        let shift = |a: i32, b: i32| {
            if a.abs() <= 18 {
                a
            } else if b.abs() <= 18 {
                b
            } else {
                0
            }
        };
        let dx = shift(area.left - rect.left, area.right - rect.right);
        let dy = shift(area.top - rect.top, area.bottom - rect.bottom);
        if dx != 0 || dy != 0 {
            SetWindowPos(
                h,
                null_mut(),
                rect.left + dx,
                rect.top + dy,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }
}
