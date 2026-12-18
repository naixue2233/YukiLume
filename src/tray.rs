//! The GPUI window stays on the foreground thread. A hidden Win32 window on
//! a dedicated thread handles notification-area events and queues commands.
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::OnceCell,
    collections::VecDeque,
    ptr::{null, null_mut, without_provenance},
    sync::{Arc, Mutex, mpsc},
    thread::{self, JoinHandle},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETVERSION,
                NIN_SELECT, NINF_KEY, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
                DestroyWindow, DispatchMessageW, GetMessageW, GetSystemMetrics, HICON,
                HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsIconic,
                KillTimer, LR_SHARED, LoadImageW, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
                PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SM_CXSMICON, SW_HIDE,
                SW_RESTORE, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageW,
                SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, TPM_BOTTOMALIGN,
                TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage,
                WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY, WM_NULL, WM_SETICON, WM_TIMER,
                WNDCLASSEXW,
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

const WM_TRAY: u32 = WM_APP + 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
const RETRY_TIMER: usize = 1;
const CLASS: PCWSTR = w!("Ramatlas.Tray.Host");

#[derive(Clone, Copy, Debug)]
pub enum TrayAction {
    Show,
    Refresh,
    TogglePause,
    Exit,
}

type Actions = Arc<Mutex<VecDeque<TrayAction>>>;

struct Host {
    actions: Actions,
    icon: NOTIFYICONDATAW,
    taskbar_created: u32,
}

thread_local! {
    // Each message thread owns one window and all its Shell data.
    static HOST: OnceCell<Host> = const { OnceCell::new() };
}

impl Host {
    fn install(&self) -> bool {
        unsafe {
            if self.icon.hIcon.is_null() || Shell_NotifyIconW(NIM_ADD, &self.icon) == 0 {
                return false;
            }
            let mut version = self.icon;
            version.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if Shell_NotifyIconW(NIM_SETVERSION, &version) == 0 {
                Shell_NotifyIconW(NIM_DELETE, &self.icon);
                return false;
            }
        }
        true
    }

    fn command(&self, event: u32, position: WPARAM) {
        let action = match event {
            NIN_SELECT | NIN_KEYSELECT => Some(TrayAction::Show),
            WM_CONTEXTMENU => menu(self.icon.hWnd, position),
            _ => None,
        };
        if let Some(action) = action
            && let Ok(mut actions) = self.actions.lock()
        {
            actions.push_back(action);
        }
    }
}

fn menu(hwnd: HWND, position: WPARAM) -> Option<TrayAction> {
    // Version 4 supplies the activation point, including keyboard invocation.
    let x = position as i16 as i32;
    let y = (position >> 16) as i16 as i32;
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        AppendMenuW(menu, MF_STRING, 1, w!("显示主窗口"));
        AppendMenuW(menu, MF_STRING, 2, w!("刷新系统数据"));
        AppendMenuW(menu, MF_STRING, 3, w!("暂停 / 恢复采样"));
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, 4, w!("退出 RAM Atlas"));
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
        match cmd {
            1 => Some(TrayAction::Show),
            2 => Some(TrayAction::Refresh),
            3 => Some(TrayAction::TogglePause),
            4 => Some(TrayAction::Exit),
            _ => None,
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    HOST.with(|cell| unsafe {
        if let Some(host) = cell.get() {
            match msg {
                WM_TRAY => {
                    host.command(lparam as u32 & 0xffff, wparam);
                    return 0;
                }
                WM_DESTROY => {
                    Shell_NotifyIconW(NIM_DELETE, &host.icon);
                    PostQuitMessage(0);
                    return 0;
                }
                _ if (msg == host.taskbar_created && msg != 0)
                    || (msg == WM_TIMER && wparam == RETRY_TIMER) =>
                {
                    // Explorer may still be initializing when it broadcasts.
                    KillTimer(hwnd, RETRY_TIMER);
                    Shell_NotifyIconW(NIM_DELETE, &host.icon);
                    if !host.install() {
                        SetTimer(hwnd, RETRY_TIMER, 2000, None);
                    }
                    return 0;
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    })
}

fn run(actions: Actions, ready: mpsc::Sender<usize>) {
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
            w!("RAM Atlas Tray"),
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
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: WM_TRAY,
        hIcon: resource_icon(unsafe { GetSystemMetrics(SM_CXSMICON) }),
        ..Default::default()
    };
    for (slot, ch) in icon
        .szTip
        .iter_mut()
        .zip("RAM Atlas · 内存分析器".encode_utf16())
    {
        *slot = ch;
    }
    let installed = HOST.with(|cell| {
        cell.get_or_init(|| Host {
            actions,
            icon,
            taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        })
        .install()
    });
    if !installed || ready.send(hwnd as usize).is_err() {
        unsafe { DestroyWindow(hwnd) };
        return;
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
    join: Option<JoinHandle<()>>,
}

impl Tray {
    pub fn spawn() -> Option<Self> {
        let actions = Actions::default();
        let thread_actions = actions.clone();
        let (tx, rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("atlas-tray".into())
            .spawn(move || run(thread_actions, tx))
            .ok()?;
        // A disconnected channel means startup failed. The application must
        // stay visible unless Explorer actually accepted the tray icon.
        let hwnd = rx.recv().ok()?;
        Some(Self {
            hwnd,
            actions,
            join: Some(join),
        })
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
            let _ = join.join();
        }
    }
}
