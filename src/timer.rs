mod store;
use crate::{core, maintenance::Action, model::size, snapshot::local_time};
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};
use store::{Plan, Store};

/// Wake the UI thread after a worker has produced a result.
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
pub(crate) struct Outcome {
    pub completed: [bool; 4],
    pub report: String,
    pub failed: bool,
}

pub(crate) const SKIPPED: &str = "其他操作进行中，本轮已跳过。";

pub(crate) fn cleanup(choices: [bool; 4]) -> Result<Outcome, String> {
    assert!(!cfg!(test), "unit tests must use simulated cleanup");
    let before = core::sample()?.available;
    let mut report = String::new();
    let mut failed = false;
    let mut completed = [false; 4];
    for (i, action) in Action::ALL.into_iter().enumerate() {
        if choices[i] {
            let result = action.run().map_or_else(
                |e| {
                    failed = true;
                    e
                },
                |_| {
                    completed[i] = true;
                    "系统已接受".into()
                },
            );
            report.push_str(&format!("{}  ·  {result}\n", action.label()));
        }
    }
    if let Ok(s) = core::sample() {
        report.push_str(&format!(
            "\n可用内存   {}  →  {}\n变化   {}{}",
            size(before),
            size(s.available),
            if s.available >= before { "+" } else { "−" },
            size(before.abs_diff(s.available))
        ));
    }
    Ok(Outcome {
        completed,
        report,
        failed,
    })
}

#[derive(Default)]
pub(crate) struct Timer {
    pub(crate) stop: Option<Sender<()>>,
    pub(crate) events: Option<Receiver<(Instant, Outcome, String)>>,
    pub(crate) gate: Arc<Mutex<()>>,
    pub(crate) minutes: u32,
    pub(crate) actions: [bool; 4],
    pub(crate) deadline: Option<Instant>,
    pub(crate) log: String,
    pub(crate) warning: Option<String>,
    store: Option<Arc<Mutex<Store>>>,
}

fn run_interval(
    stop: Receiver<()>,
    first: Duration,
    period: Duration,
    mut tick: impl FnMut() -> bool,
) {
    let mut delay = first;
    while matches!(stop.recv_timeout(delay), Err(RecvTimeoutError::Timeout)) {
        delay = period;
        if !tick() {
            return;
        }
    }
}

impl Timer {
    pub(crate) fn enabled(&self) -> bool {
        self.stop.is_some()
    }
    pub(crate) fn remaining(&self) -> Option<u64> {
        self.deadline
            .map(|t| t.saturating_duration_since(Instant::now()).as_secs())
    }
    pub(crate) fn cancel(&mut self) {
        if let Some(s) = self.stop.take() {
            let _ = s.send(());
        }
        self.events = None;
        self.deadline = None;
    }
    pub(crate) fn suspend(&mut self) {
        self.cancel();
        self.store = None;
    }

    pub(crate) fn restore(&mut self) {
        self.warning = None;
        let path = crate::prefs::config_dir().join("auto-clean.json");
        if let Err(message) = self.restore_from(&path) {
            self.warning = Some(message);
        }
    }

    fn restore_from(&mut self, path: &std::path::Path) -> Result<(), String> {
        if !path.try_exists().map_err(|e| e.to_string())? {
            return Ok(());
        }
        let mut store = Store::open(path)?;
        self.minutes = store.plan.minutes;
        self.actions = store.plan.actions;
        self.log = store.plan.log();
        if !store.plan.enabled {
            return Ok(());
        }
        let now = crate::snapshot::now();
        let delay = store.plan.resume_delay(now);
        let interval = store.plan.interval();
        if delay == interval {
            let mut plan = store.plan.clone();
            plan.set_enabled(true, now);
            store.save(plan)?;
        }
        self.store = Some(Arc::new(Mutex::new(store)));
        self.launch(
            Arc::new(|| {}),
            self.minutes,
            self.actions,
            delay,
            interval,
            cleanup,
        )
    }

    /// Persist an explicit stop. Ordinary shutdown only cancels this worker.
    pub(crate) fn disable(&mut self) -> Result<(), String> {
        self.cancel();
        let Some(owner) = self.store.take() else {
            return Ok(());
        };
        let mut store = owner.lock().map_err(|_| "定时清理状态锁异常")?;
        store.revision += 1;
        let mut plan = store.plan.clone();
        plan.set_enabled(false, crate::snapshot::now());
        if let Err(e) = store.save(plan) {
            let message = format!("本次已停止。停用状态未保存，下次启动可能恢复。{e}");
            self.warning = Some(message.clone());
            return Err(message);
        }
        self.log = store.plan.log();
        self.warning = None;
        Ok(())
    }

    pub(crate) fn schedule(
        &mut self,
        wake: Wake,
        min: u32,
        choices: [bool; 4],
    ) -> Result<(), String> {
        self.schedule_at(
            &crate::prefs::config_dir().join("auto-clean.json"),
            wake,
            min,
            choices,
        )
    }

    fn schedule_at(
        &mut self,
        path: &std::path::Path,
        wake: Wake,
        min: u32,
        choices: [bool; 4],
    ) -> Result<(), String> {
        if !Plan::valid_choices(min, choices) {
            return Err("请检查清理间隔和所选范围".into());
        }
        let owner = match &self.store {
            Some(owner) => owner.clone(),
            None => Arc::new(Mutex::new(Store::open(path)?)),
        };
        let interval = {
            let mut store = owner.lock().map_err(|_| "定时清理状态锁异常")?;
            let mut plan = store.plan.clone();
            plan.minutes = min;
            plan.actions = choices;
            plan.set_enabled(true, crate::snapshot::now());
            store.save(plan)?;
            store.revision += 1;
            self.log = store.plan.log();
            store.plan.interval()
        };
        self.warning = None;
        self.store = Some(owner);
        self.launch(wake, min, choices, interval, interval, cleanup)
    }

    fn launch(
        &mut self,
        wake: Wake,
        min: u32,
        choices: [bool; 4],
        first: Duration,
        period: Duration,
        mut job: impl FnMut([bool; 4]) -> Result<Outcome, String> + Send + 'static,
    ) -> Result<(), String> {
        self.cancel();
        let (send, stop) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let gate = self.gate.clone();
        let store = self
            .store
            .as_ref()
            .map(|state| (Arc::downgrade(state), state.lock().unwrap().revision));
        let started = std::thread::Builder::new()
            .name("atlas-timer".into())
            .spawn(move || {
                run_interval(stop, first, period, || {
                    let lease = if let Some((weak, revision)) = &store {
                        let Some(owner) = weak.upgrade() else {
                            return false;
                        };
                        if owner.lock().unwrap().revision != *revision {
                            return false;
                        }
                        Some((owner, *revision))
                    } else {
                        None
                    };
                    let mut result = match gate.try_lock() {
                        Ok(_guard) => job(choices).unwrap_or_else(|report| Outcome {
                            failed: true,
                            report,
                            ..Default::default()
                        }),
                        Err(_) => Outcome {
                            report: SKIPPED.into(),
                            ..Default::default()
                        },
                    };
                    // A stopped/replaced worker must never turn its old schedule back on.
                    let time = crate::snapshot::now();
                    let mut log = format!(
                        "最近一次定时操作   {}\n{}",
                        local_time(time, true),
                        result.report
                    );
                    if let Some((owner, revision)) = lease {
                        let mut state = owner.lock().unwrap();
                        if state.revision != revision {
                            return false;
                        }
                        let mut plan = state.plan.clone();
                        plan.record(&result, time);
                        log = plan.log();
                        if let Err(error) = state.save(plan) {
                            result.failed = true;
                            result.report.push_str(&format!("\n{error}"));
                            log.push_str(&format!("\n{error}"));
                        }
                    }
                    let again = !result.failed;
                    if tx.send((Instant::now() + period, result, log)).is_err() {
                        return false;
                    }
                    wake();
                    again
                });
            });
        if let Err(error) = started {
            self.disable()?;
            return Err(error.to_string());
        }
        self.stop = Some(send);
        self.events = Some(rx);
        self.deadline = Some(Instant::now() + first);
        self.minutes = min;
        self.actions = choices;
        Ok(())
    }
}

pub(crate) fn failure(report: &str) -> String {
    report
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .find(|line| !line.ends_with("系统已接受") && !line.trim().is_empty())
        .unwrap_or("未收到详细错误信息")
        .to_owned()
}

/// The final two non-empty lines of a report are the memory delta, which is
/// the part worth surfacing in a notification.
pub(crate) fn summary(report: &str) -> String {
    let lines: Vec<&str> = report
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.is_empty() {
        return "本轮清理已完成。".into();
    }
    lines[lines.len().saturating_sub(2)..].join("\n")
}

pub(crate) fn skipped(result: &Outcome) -> bool {
    !result.failed && result.report.trim() == SKIPPED
}

/// Title and body for a background notification, kept free of Win32 so the
/// wording and failure handling can be unit tested.
pub(crate) fn outcome_notice(result: &Outcome) -> (String, String) {
    if result.failed {
        let body = if result.report.trim().is_empty() {
            "定时任务已停止。".into()
        } else {
            format!("定时任务已停止。\n{}", failure(&result.report))
        };
        ("定时清理失败".into(), body)
    } else if skipped(result) {
        ("定时清理已跳过".into(), SKIPPED.into())
    } else {
        ("定时清理已完成".into(), summary(&result.report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_resumes_saved_plan_in_a_fresh_process() {
        const KEY: &str = "YUKILUME_TEST_TIMER_CHILD_DIR";
        if let Some(dir) = std::env::var_os(KEY) {
            let mut app = Timer::default();
            app.restore_from(&std::path::PathBuf::from(dir).join("auto-clean.json"))
                .unwrap();
            assert!(app.enabled());
            assert_eq!((app.actions, app.minutes), (OPTIONS, 15));
            assert!(app.log.contains("模拟上次结果"));
            assert!(matches!(app.remaining(), Some(1..=300)));
            app.disable().unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auto-clean.json");
        {
            let mut store = Store::open(&path).unwrap();
            let mut plan = Plan::default();
            plan.actions = OPTIONS;
            plan.record(
                &Outcome {
                    completed: OPTIONS,
                    report: "模拟上次结果".into(),
                    failed: false,
                },
                crate::snapshot::now() - 600_000,
            );
            store.save(plan).unwrap();
        }
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "timer::tests::restart_resumes_saved_plan_in_a_fresh_process",
            ])
            .env(KEY, dir.path())
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
        let state = Store::open(&path).unwrap().plan;
        assert!(!state.enabled);
        assert_eq!(state.completed, OPTIONS);
    }

    const OPTIONS: [bool; 4] = [true, false, false, true];

    #[test]
    fn restart_after_exit_preserves_rules_and_manual_stop_is_durable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auto-clean.json");
        let mut timer = Timer::default();
        timer.restore_from(&path).unwrap();
        assert!(!timer.enabled() && !path.exists());
        timer
            .schedule_at(&path, Arc::new(|| {}), 30, OPTIONS)
            .unwrap();
        let mut second = Timer::default();
        assert!(second.restore_from(&path).is_err());
        assert!(!second.enabled());
        let replacement = [false, true, false, false];
        timer
            .schedule_at(&path, Arc::new(|| {}), 20, replacement)
            .unwrap();
        let saved = std::fs::read(&path).unwrap();
        timer.cancel();
        drop(timer);
        let mut restarted = Timer::default();
        restarted.restore_from(&path).unwrap();
        assert!(restarted.enabled());
        assert_eq!((restarted.minutes, restarted.actions), (20, replacement));
        assert!(restarted.remaining().unwrap() > 1170);
        assert_eq!(std::fs::read(&path).unwrap(), saved);
        restarted.disable().unwrap();
        drop(restarted);
        let mut after = Timer::default();
        after.restore_from(&path).unwrap();
        assert!(!after.enabled());
        assert_eq!((after.minutes, after.actions), (20, replacement));
    }

    #[test]
    fn worker_saves_before_delivery_and_failed_round_stays_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auto-clean.json");
        let mut timer = Timer::default();
        timer
            .schedule_at(&path, Arc::new(|| {}), 15, OPTIONS)
            .unwrap();
        let mut round = 0;
        timer
            .launch(
                Arc::new(|| {}),
                15,
                OPTIONS,
                Duration::from_millis(1),
                Duration::from_millis(15),
                move |actions| {
                    round += 1;
                    Ok(Outcome {
                        completed: if round == 1 {
                            actions
                        } else {
                            [true, false, false, false]
                        },
                        report: format!("模拟清理 {round}"),
                        failed: round == 2,
                    })
                },
            )
            .unwrap();
        let rx = timer.events.as_ref().unwrap();
        assert!(!rx.recv_timeout(Duration::from_secs(2)).unwrap().1.failed);
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().1.failed);
        drop(timer);
        let mut restored = Timer::default();
        restored.restore_from(&path).unwrap();
        assert!(!restored.enabled());
        assert!(restored.log.contains("模拟清理 2"));
        let state = Store::open(&path).unwrap().plan;
        assert!(state.last_run_ms.is_some() && state.last_failed);
        assert_eq!(state.completed, [true, false, false, false]);
        assert_eq!(state.next_run_ms, None);
    }

    #[test]
    fn manual_stop_wins_over_late_worker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auto-clean.json");
        let mut timer = Timer::default();
        timer
            .schedule_at(&path, Arc::new(|| {}), 5, OPTIONS)
            .unwrap();
        let (entered, started) = mpsc::channel();
        let (resume, wait) = mpsc::channel();
        timer
            .launch(
                Arc::new(|| {}),
                5,
                OPTIONS,
                Duration::ZERO,
                Duration::from_secs(300),
                move |_| {
                    entered.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(3)).unwrap();
                    Ok(Outcome {
                        report: "过期结果".into(),
                        ..Default::default()
                    })
                },
            )
            .unwrap();
        started.recv_timeout(Duration::from_secs(2)).unwrap();
        let events = timer.events.take().unwrap();
        timer.disable().unwrap();
        resume.send(()).unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(2)),
            Err(RecvTimeoutError::Disconnected)
        ));
        let state = Store::open(&path).unwrap().plan;
        assert!(!state.enabled && state.report.is_empty());
    }

    #[test]
    fn persistence_failure_does_not_arm_worker_or_overwrite_an_unknown_version() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auto-clean.json");
        std::fs::write(&path, r#"{"version":99,"enabled":true}"#).unwrap();
        let original = std::fs::read(&path).unwrap();
        let mut timer = Timer::default();
        assert!(timer.restore_from(&path).is_err());
        assert!(
            timer
                .schedule_at(&path, Arc::new(|| {}), 5, OPTIONS)
                .is_err()
        );
        assert!(!timer.enabled());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert!(
            timer
                .schedule_at(&path.join("no-write"), Arc::new(|| {}), 5, OPTIONS)
                .is_err()
        );
        assert!(!timer.enabled());
    }

    #[test]
    fn interval_stops_and_validation() {
        let (tx, rx) = mpsc::channel();
        let mut rounds = 0;
        run_interval(
            rx,
            Duration::from_millis(3),
            Duration::from_millis(3),
            || {
                rounds += 1;
                if rounds == 2 {
                    tx.send(()).unwrap();
                }
                true
            },
        );
        assert_eq!(rounds, 2);
        let (_keep, rx) = mpsc::channel::<()>();
        run_interval(
            rx,
            Duration::from_millis(2),
            Duration::from_millis(2),
            || {
                rounds += 1;
                false
            },
        );
        assert_eq!(rounds, 3);
        let wake: Wake = Arc::new(|| {});
        let mut t = Timer::default();
        assert!(!t.enabled());
        assert!(
            t.schedule(wake.clone(), 0, [true, false, false, false])
                .is_err()
        );
        assert!(t.schedule(wake.clone(), 1, [false; 4]).is_err());
        assert!(t.schedule(wake, 10, [false, false, true, true]).is_err());
    }

    #[test]
    fn worker_delivers_results_and_stops_on_error() {
        let wake: Wake = Arc::new(|| {});
        let mut t = Timer::default();
        let options = [false, true, false, true];
        let mut n = 0;
        t.launch(
            wake,
            1,
            options,
            Duration::from_millis(10),
            Duration::from_millis(10),
            move |chosen| {
                assert_eq!(chosen, options);
                n += 1;
                if n == 2 {
                    return Err("模拟权限不足".into());
                }
                Ok(Outcome {
                    completed: [false; 4],
                    report: "模拟成功".into(),
                    failed: false,
                })
            },
        )
        .unwrap();
        let rx = t.events.as_ref().unwrap();
        let first = rx.recv_timeout(Duration::from_secs(2)).unwrap().1;
        assert!(!first.failed);
        assert_eq!(first.report, "模拟成功");
        assert!(rx.recv_timeout(Duration::from_secs(2)).unwrap().1.failed);
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(RecvTimeoutError::Disconnected)
        ));
        t.cancel();
        assert!(!t.enabled());
        assert!(t.remaining().is_none());
    }

    #[test]
    fn notices_summarize_memory_delta_and_failures() {
        let partial = Outcome {
            completed: [false; 4],
            report: "第一项  ·  系统已接受\n第二项  ·  拒绝访问\n\n可用内存  1 GiB\n变化 +0 B"
                .into(),
            failed: true,
        };
        assert!(outcome_notice(&partial).1.contains("拒绝访问"));
        let success = Outcome {
            completed: [false; 4],
            report:
                "缩减进程工作集  ·  系统已接受\n\n可用内存   8.00 GiB  →  8.50 GiB\n变化   +512 MiB"
                    .into(),
            failed: false,
        };
        assert_eq!(
            summary(&success.report),
            "可用内存   8.00 GiB  →  8.50 GiB\n变化   +512 MiB"
        );
        assert_eq!(
            outcome_notice(&success),
            (
                "定时清理已完成".into(),
                "可用内存   8.00 GiB  →  8.50 GiB\n变化   +512 MiB".into()
            )
        );
        assert!(!skipped(&success));

        let skipping = Outcome {
            completed: [false; 4],
            report: SKIPPED.into(),
            failed: false,
        };
        assert!(skipped(&skipping));
        assert_eq!(
            outcome_notice(&skipping),
            ("定时清理已跳过".into(), SKIPPED.into())
        );

        let failed = Outcome {
            completed: [false; 4],
            report: "缩减进程工作集  ·  拒绝访问".into(),
            failed: true,
        };
        assert_eq!(
            outcome_notice(&failed),
            (
                "定时清理失败".into(),
                "定时任务已停止。\n缩减进程工作集  ·  拒绝访问".into()
            )
        );
        let empty = Outcome {
            completed: [false; 4],
            report: String::new(),
            failed: true,
        };
        assert_eq!(
            outcome_notice(&empty),
            ("定时清理失败".into(), "定时任务已停止。".into())
        );
    }
}
