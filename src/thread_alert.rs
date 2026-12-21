//! Live window responsiveness, kept out of saved memory samples and history.
use super::{Atlas, Context, View};
use std::{
    collections::BTreeMap,
    ptr::null_mut,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LocalFree},
        System::{
            LibraryLoader::{GetModuleHandleW, GetProcAddress},
            Threading::{
                GetProcessIdOfThread, OpenProcess, OpenThread, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW, THREAD_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, IsHungAppWindow,
            IsWindowVisible,
        },
    },
    core::{PWSTR, w},
};

const INTERVAL: Duration = Duration::from_secs(2);
const MAX_AGE: Duration = Duration::from_secs(8);

#[derive(Debug, Eq, PartialEq)]
pub struct Alert {
    pub process_id: u32,
    pub process_name: Option<String>,
    pub thread_id: u32,
    pub thread_name: Option<String>,
    pub window_title: String,
}

fn process_name(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // Only the executable name is retained. An inaccessible process still has a PID.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(handle, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
    }
    let file = path
        .get(..len as usize)?
        .rsplit(|&c| c == b'\\' as u16)
        .next()?;
    (!file.is_empty()).then(|| String::from_utf16_lossy(file))
}

// Read names only for affected threads. Earlier Windows 10 versions may lack this export.
fn thread_description(pid: u32, tid: u32) -> Option<String> {
    type GetDescription = unsafe extern "system" fn(HANDLE, *mut PWSTR) -> i32;
    // SAFETY: the optional export has the GetThreadDescription ABI. Its successful
    // result is a NUL-terminated, LocalAlloc-owned UTF-16 string.
    unsafe {
        let module = GetModuleHandleW(w!("kernel32.dll"));
        if module.is_null() {
            return None;
        }
        let address = GetProcAddress(module, c"GetThreadDescription".as_ptr().cast())?;
        let get_description: GetDescription = std::mem::transmute(address);
        let handle = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, tid);
        if handle.is_null() {
            return None;
        }
        let mut raw = null_mut();
        let ok = GetProcessIdOfThread(handle) == pid && get_description(handle, &mut raw) >= 0;
        CloseHandle(handle);
        if !ok || raw.is_null() {
            if !raw.is_null() {
                LocalFree(raw.cast());
            }
            return None;
        }
        let len = (0..256).take_while(|&i| raw.add(i).read() != 0).count();
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
        LocalFree(raw.cast());
        let name = name.trim();
        (!name.is_empty()).then(|| name.to_owned())
    }
}

fn hung_owner(window: HWND) -> Option<HWND> {
    // IsHungAppWindow always reports Windows' ghost windows as hung. Resolve
    // those to their original (possibly hidden) window before looking up its TID.
    unsafe {
        if IsWindowVisible(window) == 0 || IsHungAppWindow(window) == 0 {
            return None;
        }
        let mut class = [0u16; 16];
        let n = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
        if n == 0 {
            return None;
        }
        if !class[..n as usize]
            .iter()
            .copied()
            .eq("Ghost".encode_utf16())
        {
            return Some(window);
        }
        let user32 = GetModuleHandleW(w!("user32.dll"));
        if user32.is_null() {
            return None;
        }
        let address = GetProcAddress(user32, c"HungWindowFromGhostWindow".as_ptr().cast())?;
        let original: unsafe extern "system" fn(HWND) -> HWND = std::mem::transmute(address);
        let hwnd = original(window);
        (!hwnd.is_null() && IsHungAppWindow(hwnd) != 0).then_some(hwnd)
    }
}

type ByThread = BTreeMap<(u32, u32), Alert>;

unsafe extern "system" fn inspect_window(window: HWND, context: isize) -> i32 {
    let Some(hwnd) = hung_owner(window) else {
        return 1;
    };
    let mut pid = 0;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    // EnumWindows invokes this callback synchronously on the scanning thread.
    let alerts = unsafe { &mut *(context as *mut ByThread) };
    if tid == 0 || pid == 0 || pid == std::process::id() || alerts.contains_key(&(pid, tid)) {
        return 1;
    }
    let mut title = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) }
        .clamp(0, title.len() as i32);
    let process_name = process_name(pid);
    let thread_name = thread_description(pid, tid);
    let mut current_pid = 0;
    if unsafe { GetWindowThreadProcessId(hwnd, &mut current_pid) } == tid && current_pid == pid {
        alerts.insert(
            (pid, tid),
            Alert {
                process_id: pid,
                process_name,
                thread_id: tid,
                thread_name,
                window_title: String::from_utf16_lossy(&title[..n as usize]),
            },
        );
    }
    1
}

fn scan() -> Option<Vec<Alert>> {
    let mut alerts = ByThread::new();
    // SAFETY: the map stays alive and is only borrowed by the synchronous callback.
    let ok = unsafe { EnumWindows(Some(inspect_window), (&raw mut alerts) as isize) };
    (ok != 0).then(|| alerts.into_values().collect())
}

fn is_fresh(started: Instant, now: Instant) -> bool {
    now.saturating_duration_since(started) < MAX_AGE
}

#[derive(Default)]
pub struct Watch {
    pending: Option<Receiver<Option<Vec<Alert>>>>,
    started: Option<Instant>,
    current: Option<(Instant, Vec<Alert>)>,
}

impl Watch {
    pub fn alerts(&self, now: Instant) -> Option<&[Alert]> {
        self.current
            .as_ref()
            .and_then(|(at, alerts)| is_fresh(*at, now).then_some(alerts.as_slice()))
    }

    pub(super) fn record(&mut self, at: Instant, alerts: Vec<Alert>) -> bool {
        let changed = self.alerts(at) != Some(alerts.as_slice());
        self.current = Some((at, alerts));
        changed
    }

    fn poll(&mut self, now: Instant) -> bool {
        if let (Some(rx), Some(at)) = (&self.pending, self.started) {
            match rx.try_recv() {
                Ok(result) => {
                    self.pending = None;
                    if is_fresh(at, now) {
                        if let Some(alerts) = result {
                            return self.record(at, alerts);
                        }
                    }
                    self.started = Some(now);
                }
                Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.started = Some(now);
                }
                Err(TryRecvError::Empty) if !is_fresh(at, now) => {
                    // A stuck enumeration must not block future scans forever.
                    self.pending = None;
                    self.started = Some(now);
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if self.alerts(now).is_none() {
            return self.current.take().is_some();
        }
        false
    }

    pub fn update(&mut self, active: bool, now: Instant, cx: &mut Context<Atlas>) {
        if !active {
            if self.current.take().is_some() {
                cx.notify();
            }
            // A scan that finishes after leaving the live view must not be adopted
            // when the user returns. Its receiver is dropped and the next view starts fresh.
            self.pending = None;
            self.started = None;
            return;
        }
        if self.poll(now) {
            cx.notify();
        }
        if self.pending.is_none()
            && self
                .started
                .is_none_or(|at| now.duration_since(at) >= INTERVAL)
        {
            let (tx, rx) = mpsc::channel();
            self.started = Some(now);
            self.pending = Some(rx);
            cx.background_executor()
                .spawn(async move {
                    let _ = tx.send(scan());
                })
                .detach();
        }
    }
}

impl Atlas {
    pub(super) fn has_thread_alerts(&self) -> bool {
        self.view == View::Processes
            && self.live.is_none()
            && !self.studio.history
            && self
                .thread_watch
                .alerts(Instant::now())
                .is_some_and(|alerts| !alerts.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(tid: u32) -> Alert {
        Alert {
            process_id: 12,
            process_name: Some("Demo.exe".into()),
            thread_id: tid,
            thread_name: None,
            window_title: "Preview".into(),
        }
    }

    #[test]
    fn fresh_results_replace_threads_and_clear_after_recovery() {
        let mut watch = Watch::default();
        let now = Instant::now();
        assert!(watch.record(now, vec![example(34), example(56)]));
        assert!(!watch.record(now, vec![example(34), example(56)]));
        assert!(watch.record(now, vec![example(56)]));
        assert_eq!(watch.alerts(now).unwrap(), &[example(56)]);
        assert!(watch.record(now, vec![]));
        assert_eq!(watch.alerts(now), Some([].as_slice()));
    }

    #[test]
    fn failed_and_late_scans_do_not_keep_old_alerts_alive() {
        let now = Instant::now();
        let mut watch = Watch::default();
        watch.record(now, vec![example(34)]);
        let (tx, rx) = mpsc::channel();
        watch.pending = Some(rx);
        watch.started = Some(now + INTERVAL);
        tx.send(None).unwrap();
        assert!(!watch.poll(now + INTERVAL));
        assert_eq!(watch.alerts(now + INTERVAL).unwrap(), &[example(34)]);
        assert!(watch.poll(now + MAX_AGE));
        assert_eq!(watch.alerts(now + MAX_AGE), None);
        let (tx, rx) = mpsc::channel();
        watch.pending = Some(rx);
        tx.send(Some(vec![example(34)])).unwrap();
        watch.poll(now + INTERVAL + MAX_AGE);
        assert!(watch.current.is_none() && watch.pending.is_none());
    }

    #[test]
    fn a_scan_that_stalls_is_abandoned_and_can_be_retried() {
        let now = Instant::now();
        let mut watch = Watch::default();
        let (_tx, rx) = mpsc::channel();
        watch.pending = Some(rx);
        watch.started = Some(now);

        assert!(!watch.poll(now + MAX_AGE));
        assert!(watch.pending.is_none());
        assert_eq!(watch.started, Some(now + MAX_AGE));
    }

    #[test]
    fn responsive_windows_are_not_flagged() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        };
        // An off-screen test window exercises the real Win32 predicate, including visibility.
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("YukiLume test"),
                WS_POPUP,
                -32000,
                -32000,
                1,
                1,
                null_mut(),
                null_mut(),
                null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            assert!(hung_owner(hwnd).is_none());
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            assert_ne!(IsWindowVisible(hwnd), 0);
            assert!(hung_owner(hwnd).is_none());
            DestroyWindow(hwnd);
        }
    }

    #[test]
    #[ignore = "requires an interactive desktop and the Windows hung-window timeout"]
    fn live_window_stall_and_recovery() {
        use std::{os::windows::process::CommandExt, process::Command, thread::sleep};
        use windows_sys::Win32::{
            System::Threading::GetCurrentThreadId, UI::WindowsAndMessaging::*,
        };
        const CHILD: &str = "YUKILUME_TEST_WINDOW";
        if std::env::var_os(CHILD).is_some() {
            // Only stall this test subprocess. Two windows share one message queue.
            unsafe {
                let title: Vec<_> = format!("test-{}\0", GetCurrentThreadId())
                    .encode_utf16()
                    .collect();
                let windows = [0, 1].map(|_| {
                    CreateWindowExW(
                        WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                        w!("STATIC"),
                        title.as_ptr(),
                        WS_POPUP | WS_VISIBLE,
                        -32000,
                        -32000,
                        1,
                        1,
                        null_mut(),
                        null_mut(),
                        null_mut(),
                        std::ptr::null(),
                    )
                });
                let pump = || {
                    let mut msg = MSG::default();
                    while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&msg);
                    }
                };
                pump();
                PostMessageW(windows[0], WM_NULL, 0, 0);
                sleep(Duration::from_secs(9));
                for _ in 0..50 {
                    pump();
                    sleep(Duration::from_millis(40));
                }
                for hwnd in windows {
                    DestroyWindow(hwnd);
                }
            }
            return;
        }
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "thread_alert::tests::live_window_stall_and_recovery",
            ])
            .env(CHILD, "1")
            .creation_flags(0x08000000)
            .spawn()
            .unwrap();
        let mut detected = false;
        let mut recovered = false;
        while child.try_wait().unwrap().is_none() {
            let mut alerts = scan().unwrap();
            alerts.retain(|a| a.process_id == child.id());
            if let Some(alert) = alerts.first() {
                assert_eq!(alerts.len(), 1);
                assert_eq!(alert.window_title, format!("test-{}", alert.thread_id));
                detected = true;
            } else if detected && child.try_wait().unwrap().is_none() {
                recovered = true;
            }
            sleep(Duration::from_millis(150));
        }
        assert!(child.wait().unwrap().success());
        assert!(
            detected && recovered,
            "detected={detected}, recovered={recovered}"
        );
    }
}
