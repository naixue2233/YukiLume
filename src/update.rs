//! Read-only update checks. No downloaded data is used as a URL or executed.
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    ffi::c_void,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};
use windows_sys::Win32::Networking::WinHttp::*;

const START_DELAY: Duration = Duration::from_secs(12);
const TIME_LIMIT: Duration = Duration::from_secs(20);
const BODY_LIMIT: usize = 512 * 1024;
const TIMEOUT: &str = "连接超时，请稍后重试";
const RELEASES: &str = "https://github.com/naixue2233/YukiLume/releases";
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, PartialEq)]
pub enum Status {
    Idle,
    Checking,
    Current,
    Ahead(String),
    Available(Details),
    Failed(String),
}

impl Status {
    pub fn label(&self) -> String {
        match self {
            Self::Idle => "仅检查 GitHub 正式版".into(),
            Self::Checking => "正在检查更新…".into(),
            Self::Current => "已是最新正式版".into(),
            Self::Ahead(tag) => format!("当前版本高于最新正式版 {tag}"),
            Self::Available(info) => format!("发现新版本 {}", info.tag),
            Self::Failed(reason) => format!("检查失败 · {reason}"),
        }
    }

    pub fn url(&self) -> String {
        match self {
            Self::Available(info) => format!("{RELEASES}/tag/{}", info.tag),
            _ => RELEASES.to_owned(),
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Details {
    pub tag: String,
    version: String,
    pub notes: String,
    pub published: String,
}

// A reminder is local to this device and never imported with a theme or settings.
#[derive(Serialize, Deserialize)]
struct Reminder {
    version: String,
    at_ms: u64,
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

fn snoozed(path: &std::path::Path, version: &str, now: u64) -> bool {
    use std::io::Read;
    std::fs::File::open(path)
        .ok()
        .and_then(|file| serde_json::from_reader::<_, Reminder>(file.take(1024)).ok())
        .is_some_and(|r| {
            r.version == version && now.checked_sub(r.at_ms).is_some_and(|age| age < DAY_MS)
        })
}

fn remember(path: &std::path::Path, version: &str, now: u64) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let record = Reminder {
        version: version.to_owned(),
        at_ms: now,
    };
    crate::snapshot::atomic_write(path, |out| Ok(serde_json::to_writer(out, &record)?))
}

fn reminder_path() -> std::path::PathBuf {
    crate::prefs::config_dir().join("update-reminder.json")
}

pub struct State {
    pub status: Status,
    auto_at: Option<Instant>,
    pending: Option<(Instant, Receiver<Result<Status, String>>)>,
    pub browser_failed: bool,
    manual: bool,
    prompt_pending: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            status: Status::Idle,
            auto_at: Some(Instant::now() + START_DELAY),
            pending: None,
            browser_failed: false,
            manual: false,
            prompt_pending: false,
        }
    }
}

impl State {
    pub fn start(&mut self, manual: bool) {
        self.auto_at = None;
        if self.pending.is_some() {
            return;
        }
        self.manual = manual;
        self.prompt_pending = false;
        self.browser_failed = false;
        let (tx, rx) = mpsc::channel();
        let deadline = Instant::now() + TIME_LIMIT;
        match std::thread::Builder::new()
            .name("update-check".into())
            .spawn(move || {
                let _ = tx.send(fetch(deadline).and_then(|body| compare(CURRENT, &body)));
            }) {
            Ok(_) => {
                self.pending = Some((deadline, rx));
                self.status = Status::Checking;
            }
            Err(_) => self.status = Status::Failed("无法启动检查任务，请重试".into()),
        }
    }

    // Called by the existing UI timer. Never block the sampler or the GPUI thread.
    pub fn poll(&mut self, enabled: bool, now: Instant) -> bool {
        if self.auto_at.is_some_and(|at| now >= at) {
            self.auto_at = None;
            if enabled {
                self.start(false);
                return true;
            }
        }
        let Some((deadline, rx)) = &self.pending else {
            return false;
        };
        self.status = match rx.try_recv() {
            Ok(result) => result.unwrap_or_else(Status::Failed),
            Err(TryRecvError::Empty) if now < *deadline => return false,
            Err(TryRecvError::Empty) => Status::Failed(TIMEOUT.into()),
            Err(TryRecvError::Disconnected) => Status::Failed("检查意外中止，请重试".into()),
        };
        self.pending = None;
        if !self.manual && (!enabled || matches!(self.status, Status::Failed(_))) {
            self.status = Status::Idle;
        }
        self.prompt_pending = matches!(&self.status, Status::Available(_));
        true
    }

    pub fn take_prompt(&mut self, enabled: bool, visible: bool) -> bool {
        if !self.prompt_pending {
            return false;
        }
        self.take_prompt_at(enabled, visible, &reminder_path(), crate::snapshot::now())
    }

    fn take_prompt_at(
        &mut self,
        enabled: bool,
        visible: bool,
        path: &std::path::Path,
        now: u64,
    ) -> bool {
        if !self.prompt_pending {
            return false;
        }
        if !self.manual && !enabled {
            self.prompt_pending = false;
            return false;
        }
        if !visible {
            return false;
        }
        self.prompt_pending = false;
        let Status::Available(details) = &self.status else {
            return false;
        };
        self.manual || !snoozed(path, &details.version, now)
    }

    pub fn mark_shown(&mut self) {
        self.prompt_pending = false;
        if let Status::Available(details) = &self.status {
            let _ = remember(&reminder_path(), &details.version, crate::snapshot::now());
        }
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    published_at: Option<String>,
}

// Show a bounded, plain-text summary. Never render remote HTML or follow links from the notes.
fn summary(body: &str) -> String {
    let mut notes = String::new();
    for line in body.lines() {
        let line = line.trim().trim_start_matches('#').trim().replace("**", "");
        if line.is_empty() || line.starts_with('[') || line.starts_with("<!--") {
            continue;
        }
        if !notes.is_empty() {
            notes.push('\n');
        }
        if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            notes.push_str("• ");
            notes.push_str(item);
        } else {
            notes.push_str(&line);
        }
        if notes.len() > 3600 {
            break;
        }
    }
    let mut text = notes
        .chars()
        .filter(|&c| c == '\n' || !c.is_control())
        .take(1201)
        .collect::<String>();
    if text.chars().count() > 1200 {
        text.pop();
        text.push('…');
    }
    if text.is_empty() {
        return "此版本没有提供更新说明，请前往发布页查看详情。".into();
    }
    text
}

pub(super) fn compare(current: &str, body: &[u8]) -> Result<Status, String> {
    let release: Release = serde_json::from_slice(body).map_err(|_| "发布信息格式异常")?;
    let tag = release.tag_name;
    if tag.len() > 64 || release.draft || release.prerelease {
        return Err("未获得有效的正式版信息".into());
    }
    let remote = Version::parse(tag.strip_prefix(['v', 'V']).unwrap_or(&tag))
        .map_err(|_| "发布标签不是有效版本号")?;
    if !remote.pre.is_empty() {
        return Err("未获得有效的正式版信息".into());
    }
    let local = Version::parse(current).map_err(|_| "本地版本号无效")?;
    Ok(match remote.cmp_precedence(&local) {
        Ordering::Greater => {
            let published = release
                .published_at
                .as_deref()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .and_then(|t| u64::try_from(t.timestamp_millis()).ok())
                .map(|ms| crate::snapshot::local_time(ms, true))
                .unwrap_or_else(|| "暂无发布时间".into());
            Status::Available(Details {
                version: format!("{}.{}.{}", remote.major, remote.minor, remote.patch),
                tag,
                published,
                notes: summary(release.body.as_deref().unwrap_or_default()),
            })
        }
        Ordering::Equal => Status::Current,
        Ordering::Less => Status::Ahead(tag),
    })
}

fn http_status(status: u32) -> Result<(), String> {
    match status {
        200 => Ok(()),
        403 | 429 => Err("GitHub 限流或拒绝访问，请稍后重试".into()),
        404 => Err("未找到公开的正式版".into()),
        _ => Err(format!("GitHub 返回 HTTP {status}，请稍后重试")),
    }
}

fn network_error() -> String {
    match std::io::Error::last_os_error().raw_os_error() {
        Some(12002) => TIMEOUT.into(),
        Some(12175) => "安全连接验证失败，请检查系统时间和证书".into(),
        _ => "无法连接 GitHub，请检查网络或代理".into(),
    }
}

struct Handle(*mut c_void);
impl Handle {
    fn checked(raw: *mut c_void) -> Result<Self, String> {
        if raw.is_null() {
            Err(network_error())
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

fn fetch(deadline: Instant) -> Result<Vec<u8>, String> {
    use windows_sys::core::w;
    // Synchronous WinHTTP handles stay on this worker and drop in reverse order.
    // The default certificate checks remain enabled. Never follow an API redirect.
    unsafe {
        let session = Handle::checked(WinHttpOpen(
            w!("YukiLume-UpdateCheck"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(session.0, 4000, 4000, 4000, 6000) == 0 {
            return Err(network_error());
        }
        let connection = Handle::checked(WinHttpConnect(session.0, w!("api.github.com"), 443, 0))?;
        let request = Handle::checked(WinHttpOpenRequest(
            connection.0,
            w!("GET"),
            w!("/repos/naixue2233/YukiLume/releases/latest"),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let disabled =
            WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION;
        if WinHttpSetOption(
            request.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&raw const disabled).cast(),
            size_of::<u32>() as u32,
        ) == 0
            || WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(request.0, null_mut()) == 0
        {
            return Err(network_error());
        }
        let mut code = 0u32;
        let mut len = size_of::<u32>() as u32;
        if WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&raw mut code).cast(),
            &mut len,
            null_mut(),
        ) == 0
        {
            return Err(network_error());
        }
        http_status(code)?;
        let mut data = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            if Instant::now() >= deadline {
                return Err(TIMEOUT.into());
            }
            let mut n = 0;
            if WinHttpReadData(request.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n) == 0 {
                return Err(network_error());
            }
            if n == 0 {
                return Ok(data);
            }
            if data.len() + n as usize > BODY_LIMIT {
                return Err("发布信息过大".into());
            }
            data.extend_from_slice(&buf[..n as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "tag_name": tag, "prerelease":false, "draft":false,
            "body":"## 说明\r\n- **新增** 功能", "published_at":"2026-12-19T15:34:54Z",
            "html_url":"https://example.invalid/"
        }))
        .unwrap()
    }

    #[test]
    fn semver_and_verified_release_page() {
        let result = compare("0.9.9", &release("v0.10.0")).unwrap();
        assert_eq!(result.url(), format!("{RELEASES}/tag/v0.10.0"));
        let Status::Available(info) = result else {
            panic!()
        };
        assert_eq!(info.notes, "说明\n• 新增 功能");
        assert_eq!(
            info.published,
            crate::snapshot::local_time(1797694494000, true)
        );
        assert_eq!(
            compare("1.2.3+1", &release("V1.2.3+2")),
            Ok(Status::Current)
        );
        assert!(matches!(
            compare("1.2.3-dev", &release("1.2.3")),
            Ok(Status::Available(_))
        ));
        assert!(matches!(
            compare("1.2.3", &release("1.2.2")),
            Ok(Status::Ahead(_))
        ));
    }

    #[test]
    fn unsafe_or_unstable_release_cannot_trigger_download() {
        for tag in [
            "v2.0.0-alpha.1",
            "v1.2",
            "../path",
            "v2.0.0?foo",
            "https://invalid",
            "01.0.0",
        ] {
            assert!(compare("1.0.0", &release(tag)).is_err());
        }
        for flag in ["draft", "prerelease"] {
            let mut data: serde_json::Value = serde_json::from_slice(&release("2.0.0")).unwrap();
            data[flag] = true.into();
            assert!(compare("1.0.0", &serde_json::to_vec(&data).unwrap()).is_err());
        }
        assert!(compare("1.0.0", b"{}").is_err());
        assert!(compare("1.0.0", b"not json").is_err());
        assert!(summary("").contains("发布页"));
        assert_eq!(summary(&"新".repeat(4000)).chars().count(), 1201);
        for code in [301, 403, 404, 429, 500] {
            assert!(http_status(code).is_err());
        }
    }

    #[test]
    fn snooze_is_per_version_persistent_and_has_a_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test").join("reminder.json");
        remember(&path, "1.1.0", 10).unwrap();
        assert!(snoozed(&path, "1.1.0", DAY_MS + 9));
        assert!(!snoozed(&path, "1.1.1", 11));
        assert!(!snoozed(&path, "1.1.0", DAY_MS + 10));
        assert!(!snoozed(&path, "1.1.0", 9));
        std::fs::write(&path, "invalid").unwrap();
        assert!(!snoozed(&path, "1.1.0", 11));
    }

    #[test]
    fn automatic_prompt_waits_for_window_and_respects_snooze() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.json");
        let make_check = |tag| State {
            status: compare("1.0.0", &release(tag)).unwrap(),
            prompt_pending: true,
            ..Default::default()
        };
        let mut first = make_check("v1.1.0");
        assert!(!first.take_prompt_at(true, false, &path, 100));
        assert!(first.take_prompt_at(true, true, &path, 100));
        assert!(!first.take_prompt_at(true, true, &path, 100));
        remember(&path, "1.1.0", 100).unwrap();
        assert!(!make_check("1.1.0").take_prompt_at(true, true, &path, 200));
        assert!(make_check("1.1.1").take_prompt_at(true, true, &path, 200));
        assert!(make_check("1.1.0").take_prompt_at(true, true, &path, 100 + DAY_MS));
        let mut disabled = make_check("1.2.0");
        assert!(!disabled.take_prompt_at(false, true, &path, 100));
        assert!(!disabled.take_prompt_at(true, true, &path, 101));
    }

    #[test]
    fn startup_once_and_background_errors_stay_quiet() {
        let mut state = State::default();
        let t = state.auto_at.unwrap();
        assert!(!state.poll(true, t - Duration::from_millis(1)));
        assert!(!state.poll(false, t));
        assert!(!state.poll(true, t + START_DELAY));
        let (tx, rx) = mpsc::channel();
        state.pending = Some((t, rx));
        state.status = Status::Checking;
        assert!(state.poll(true, t));
        assert_eq!(state.status, Status::Idle);
        assert!(!state.take_prompt(true, true));
        assert!(tx.send(Err("late".into())).is_err());
        for result in [
            Ok(Status::Current),
            Ok(Status::Ahead("0.1.0".into())),
            Err("offline".into()),
        ] {
            let (tx, rx) = mpsc::channel();
            state.pending = Some((t, rx));
            tx.send(result).unwrap();
            assert!(state.poll(true, t));
            assert!(!state.take_prompt(true, true));
        }
    }

    #[test]
    fn manual_check_bypasses_preferences_and_defers_until_visible() {
        let t = Instant::now();
        let (tx, rx) = mpsc::channel();
        let mut state = State {
            manual: true,
            pending: Some((t, rx)),
            auto_at: None,
            ..Default::default()
        };
        tx.send(compare("1.0.0", &release("1.1.0"))).unwrap();
        assert!(state.poll(false, t));
        assert!(!state.take_prompt(false, false));
        assert!(state.take_prompt(false, true));
        assert!(!state.take_prompt(false, true));
        let (tx, rx) = mpsc::channel();
        state.pending = Some((t, rx));
        drop(tx);
        assert!(state.poll(false, t));
        assert!(matches!(state.status, Status::Failed(_)));
        assert!(!state.take_prompt(false, true));
    }

    #[test]
    #[ignore = "requires an online GitHub connection"]
    fn live_github() {
        let body = match std::env::var_os("YUKILUME_RELEASE_FIXTURE") {
            Some(path) => std::fs::read(path).unwrap(),
            None => fetch(Instant::now() + TIME_LIMIT).unwrap(),
        };
        let status = compare(CURRENT, &body).unwrap();
        eprintln!("{}", status.label());
        assert!(matches!(compare("0.0.0", &body), Ok(Status::Available(_))));
    }
}
