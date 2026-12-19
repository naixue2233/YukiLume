//! Long history is private to this run. No physical page or file scans are retained.
use super::*;
use crate::core::{Process, Sample};
use std::collections::{HashMap, VecDeque};
pub type Key = (u32, u64);
const DAY: u64 = 86_400_000;
const LIMIT: usize = 64 << 20;
pub const MIB: u64 = 1 << 20;

#[derive(Default)]
pub struct Monitor {
    pub archive: VecDeque<Arc<Sample>>,
    bytes: usize,
    episodes: HashMap<String, (u64, bool)>,
    pub rising: Vec<(Key, String, u64)>,
    pub last_alert: Option<String>,
    last_analysis: u64,
    last_notice: Option<u64>,
    saving: Option<Receiver<Result<PathBuf, String>>>,
    pub recent_curve: std::cell::RefCell<Option<(Key, Vec<(u64, Process)>)>>,
}
fn cost(s: &Sample) -> usize {
    std::mem::size_of::<Sample>()
        + s.processes.capacity() * std::mem::size_of::<Process>()
        + s.processes.iter().map(|p| p.name.capacity()).sum::<usize>()
}
impl Monitor {
    pub fn interrupt(&mut self) {
        self.episodes.clear();
    }
    pub fn reset_alerts(&mut self) {
        self.episodes.clear();
        self.last_notice = None;
    }
    pub(super) fn collect(&mut self, s: Arc<Sample>) {
        let now = s.timestamp_ms;
        if let Some(prev) = self.archive.back() {
            if prev.timestamp_ms == now {
                return;
            } else if prev.timestamp_ms > now {
                self.archive.clear();
                self.bytes = 0;
                self.episodes.clear();
                self.last_analysis = 0;
                self.last_notice = None;
                self.rising.clear();
            } else if now - prev.timestamp_ms > 65_000 {
                self.episodes.clear();
            }
        }
        // One live endpoint, one sample per 10s, minute or three minutes as the data ages.
        self.bytes += cost(&s);
        self.archive.push_back(s);
        let mut last = None;
        let mut dropped = 0;
        self.archive.retain(|p| {
            let age = now - p.timestamp_ms;
            let stride = match age {
                0 => 1,
                1..=900_000 => 10_000,
                900_001..=3_600_000 => 60_000,
                _ => 180_000,
            };
            let bucket = (stride, p.timestamp_ms / stride);
            if age > DAY || last == Some(bucket) {
                dropped += cost(p);
                false
            } else {
                last = Some(bucket);
                true
            }
        });
        self.bytes -= dropped;
        while self.bytes > LIMIT {
            if let Some(old) = self.archive.pop_front() {
                self.bytes -= cost(&old)
            } else {
                break;
            }
        }
        if self.last_analysis == 0 || now.saturating_sub(self.last_analysis) >= 10_000 {
            self.last_analysis = now;
            self.detect(now);
        }
    }
    fn detect(&mut self, now: u64) {
        self.rising.clear();
        let mut earlier = Vec::new();
        for minutes in [10, 8, 6, 4, 2, 0] {
            let t = now.saturating_sub(minutes * 60_000);
            if minutes == 10 && self.archive.front().is_none_or(|s| s.timestamp_ms > t) {
                return;
            }
            let i = self.archive.partition_point(|s| s.timestamp_ms < t);
            let Some(s) = self.archive.get(i) else { return };
            if s.timestamp_ms.abs_diff(t) > 45_000 || now < minutes * 60_000 {
                return;
            }
            earlier.push(s);
        }
        let mut series = HashMap::<Key, Vec<u64>>::new();
        for s in earlier {
            for p in &s.processes {
                series
                    .entry((p.pid, p.started))
                    .or_default()
                    .push(p.private_commit);
            }
        }
        for p in &self.archive.back().unwrap().processes {
            let key = (p.pid, p.started);
            if let Some(v) = series.get(&key)
                && v.len() == 6
                && v.windows(2).filter(|a| a[1] > a[0]).count() >= 4
            {
                let growth = p.private_commit.saturating_sub(v[0]);
                if growth >= 128 * MIB {
                    self.rising.push((key, p.name.clone(), growth));
                }
            }
        }
        self.rising.sort_by_key(|v| std::cmp::Reverse(v.2));
    }
    fn alert(&mut self, s: &Sample, opt: &studio::Options) -> Option<String> {
        let now = s.timestamp_ms;
        let mut active = Vec::new();
        if opt.threshold > 0 && s.total > 0 {
            let ratio = (s.total.saturating_sub(s.available) as u128 * 100 / s.total as u128) as u8;
            if ratio >= opt.threshold {
                active.push((String::new(), format!("物理内存 {ratio}%")));
            }
        }
        if opt.watches.values().any(|v| *v > 0) {
            let mut totals = HashMap::<String, u64>::new();
            for p in &s.processes {
                let key = p.name.to_lowercase();
                if opt.watches.contains_key(&key) {
                    let entry = totals.entry(key).or_default();
                    *entry = entry.saturating_add(p.working_set);
                }
            }
            for (name, &limit) in &opt.watches {
                let used = totals.get(name).copied().unwrap_or_default();
                if limit > 0 && used >= u64::from(limit) * MIB {
                    active.push((name.clone(), format!("{name} 工作集 {}", bytes(used))));
                }
            }
        }
        self.episodes
            .retain(|key, _| active.iter().any(|(k, _)| k == key));
        if self
            .last_notice
            .is_some_and(|t| now.saturating_sub(t) < 300_000)
        {
            for (k, _) in active {
                self.episodes.entry(k).or_insert((now, false));
            }
            return None;
        }
        let mut messages = Vec::new();
        for (k, msg) in active {
            let (since, sent) = self.episodes.entry(k).or_insert((now, false));
            if !*sent && now.saturating_sub(*since) >= u64::from(opt.hold) * 1000 {
                messages.push(msg);
                *sent = true;
            }
        }
        if messages.is_empty() {
            return None;
        }
        self.last_notice = Some(now);
        let mut sorted = s.processes.iter().collect::<Vec<_>>();
        sorted.sort_unstable_by_key(|p| std::cmp::Reverse(p.working_set));
        let top = sorted
            .iter()
            .take(3)
            .map(|p| format!("{}  {}", p.name, bytes(p.working_set)))
            .collect::<Vec<_>>()
            .join("\n");
        Some(format!("{}\n工作集前三\n{}", messages.join(" · "), top))
    }
}
impl Atlas {
    pub(super) fn record_sample(&mut self) {
        let s = self.snap.system.clone();
        *self.monitor.recent_curve.borrow_mut() = None;
        self.monitor.collect(s.clone());
        if self.headless {
            return;
        }
        let Some(alert) = self.monitor.alert(&s, &self.prefs.studio) else {
            return;
        };
        self.monitor.last_alert = Some(format!(
            "{}  {}",
            local_time(s.timestamp_ms, false),
            alert.replace('\n', " · ")
        ));
        self.note(alert.lines().next().unwrap_or("内存预警").to_owned());
        if self.notifications
            && let Some(tray) = &self.tray
        {
            tray.notify(tray::Notice::warning("YukiLume 内存预警", alert));
        }
        if self.prefs.studio.capture && self.monitor.saving.is_none() {
            let snapshot = Snapshot {
                system: s,
                history: self.snap.history.clone(),
                boot_id: self.snap.boot_id,
                trends: self.snap.trends.clone(),
                standby_gaps: self.snap.standby_gaps.clone(),
                ..Default::default()
            };
            let (tx, rx) = mpsc::channel();
            self.monitor.saving = Some(rx);
            let _ = std::thread::Builder::new()
                .name("atlas-alert".into())
                .spawn(move || {
                    let _ = tx.send(save_alert(&snapshot, &prefs::config_dir().join("Alerts")));
                });
        }
    }
    pub(super) fn poll_alert(&mut self, cx: &mut Context<Self>) {
        let Some(rx) = &self.monitor.saving else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(mpsc::TryRecvError::Empty) => return,
            _ => Err("快照任务未完成".to_string()),
        };
        self.monitor.saving = None;
        let message = match result {
            Ok(p) => format!("预警快照已保存到 {}", p.display()),
            Err(e) => format!("预警快照未保存。{e}"),
        };
        if let Some(a) = &mut self.monitor.last_alert {
            a.push_str(" · ");
            a.push_str(&message);
        }
        self.note(message);
        cx.notify();
    }
}
fn save_alert(s: &Snapshot, dir: &std::path::Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let n = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|f| f.path().extension().is_some_and(|ext| ext == "ratlas"))
        .take(20)
        .count();
    if n >= 20 {
        return Err("Alerts 中最多自动保存 20 份，请先移走旧快照。".into());
    }
    let path = dir.join(format!(
        "Alert-{}-{}.ratlas",
        s.system.timestamp_ms,
        std::process::id()
    ));
    if path.exists() {
        return Err("同名快照已存在".into());
    }
    s.save(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::{DAY, MIB, Monitor, Process, Sample, Snapshot, save_alert};
    use crate::studio::Options;
    use std::sync::Arc;
    fn sample(t: u64, ws: u64) -> Sample {
        Sample {
            timestamp_ms: t,
            page_size: 4096,
            total: 2048 * MIB,
            available: 64 * MIB,
            processes: vec![Process {
                pid: 9,
                started: 1,
                name: "App.exe".into(),
                working_set: ws * MIB,
                private_commit: ws * MIB,
                ..Default::default()
            }],
            ..Default::default()
        }
    }
    #[test]
    fn history_ages_to_a_day_and_resets_on_clock_change() {
        let mut m = Monitor::default();
        for i in 0..=8900 {
            m.collect(Arc::new(sample(i * 10_000, 1)));
        }
        let first = m.archive.front().unwrap().timestamp_ms;
        assert!((DAY - 180_000..=DAY).contains(&(89_000_000 - first)));
        assert!(m.archive.len() <= 605);
        assert_eq!(
            m.bytes,
            m.archive.iter().map(|s| super::cost(s)).sum::<usize>()
        );
        m.collect(Arc::new(sample(1, 1)));
        assert_eq!(m.archive.len(), 1);
    }
    #[test]
    fn alert_waits_for_continuous_pressure_aggregates_names_and_cools_down() {
        let mut m = Monitor::default();
        let mut opt = Options {
            threshold: 90,
            hold: 30,
            ..Default::default()
        };
        opt.watches.insert("app.exe".into(), 100);
        let mut s = sample(0, 60);
        for (pid, name, ws) in [(2, "app.EXE", 50), (3, "Third", 30), (4, "Fourth", 1)] {
            s.processes.push(Process {
                pid,
                name: name.to_owned(),
                working_set: ws * MIB,
                ..Default::default()
            });
        }
        assert!(m.alert(&s, &opt).is_none());
        s.timestamp_ms = 29_999;
        assert!(m.alert(&s, &opt).is_none());
        m.interrupt();
        assert!(m.alert(&s, &opt).is_none());
        s.timestamp_ms = 59_999;
        let notice = m.alert(&s, &opt).unwrap();
        assert!(
            notice.contains("物理内存")
                && notice.contains("app.exe")
                && notice.contains("Third")
                && !notice.contains("Fourth")
        );
        s.timestamp_ms += 1000;
        s.available = 1024 * MIB;
        s.processes[0].working_set = 1;
        assert!(m.alert(&s, &opt).is_none());
        s.available = 0;
        s.timestamp_ms += 1000;
        assert!(m.alert(&s, &opt).is_none());
        s.timestamp_ms += 50_000;
        assert!(m.alert(&s, &opt).is_none());
        s.timestamp_ms += 250_000;
        assert!(m.alert(&s, &opt).is_some());
        s.timestamp_ms += 400_000;
        assert!(m.alert(&s, &opt).is_none());
    }
    #[test]
    fn growth_requires_consistency_and_matching_start_time() {
        let mut m = Monitor::default();
        for i in 0..=60 {
            m.collect(Arc::new(sample(10_000 * i, i * 3)));
        }
        assert_eq!(m.rising[0].2, 180 * MIB);
        let mut reused = sample(610_000, 500);
        reused.processes[0].started = 2;
        m.collect(Arc::new(reused));
        assert!(m.rising.is_empty());
        let mut spike = Monitor::default();
        for i in 0..=60 {
            spike.collect(Arc::new(sample(i * 10_000, if i == 60 { 500 } else { 1 })));
        }
        assert!(spike.rising.is_empty());
    }
    #[test]
    fn snapshots_verify_boot_identity_and_never_prune_user_files() {
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = vec![];
        for i in 1..=20 {
            let id = match i {
                1 => None,
                2 => Some([1; 16]),
                _ => Some([2; 16]),
            };
            paths.push(
                save_alert(
                    &Snapshot {
                        boot_id: id,
                        system: Arc::new(sample(i, 20)),
                        ..Default::default()
                    },
                    tmp.path(),
                )
                .unwrap(),
            );
        }
        assert!(!crate::compare::open_pair(&paths[0..2]).unwrap().verified);
        assert!(crate::compare::open_pair(&paths[1..3]).is_err());
        assert!(crate::compare::open_pair(&paths[2..4]).unwrap().verified);
        assert!(save_alert(&Snapshot::default(), tmp.path()).is_err());
        assert!(paths.iter().all(|p| p.exists()));
    }
}
