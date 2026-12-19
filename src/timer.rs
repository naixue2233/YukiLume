use crate::{core, maintenance::Action, model::size, snapshot::local_time};
use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    time::{Duration, Instant},
};

/// Wake the UI thread after a worker has produced a result.
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

pub(crate) struct Outcome {
    pub report: String,
    pub failed: bool,
}

pub(crate) const SKIPPED: &str = "其他操作进行中，本轮已跳过。";

pub(crate) fn cleanup(choices: [bool; 4]) -> Result<Outcome, String> {
    let before = core::sample()?.available;
    let mut report = String::new();
    let mut failed = false;
    for (i, action) in Action::ALL.into_iter().enumerate() {
        if choices[i] {
            let result = action.run().map_or_else(
                |e| {
                    failed = true;
                    e
                },
                |_| "系统已接受".into(),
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
    Ok(Outcome { report, failed })
}

#[derive(Default)]
pub(crate) struct Timer {
    pub(crate) stop: Option<Sender<()>>,
    pub(crate) events: Option<Receiver<(Instant, Outcome)>>,
    pub(crate) gate: Arc<Mutex<()>>,
    pub(crate) minutes: u32,
    pub(crate) actions: [bool; 4],
    pub(crate) deadline: Option<Instant>,
    pub(crate) log: String,
}

fn run_interval(stop: Receiver<()>, period: Duration, mut tick: impl FnMut() -> bool) {
    while matches!(stop.recv_timeout(period), Err(RecvTimeoutError::Timeout)) {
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
    pub(crate) fn schedule(
        &mut self,
        wake: Wake,
        min: u32,
        choices: [bool; 4],
    ) -> Result<(), String> {
        if !(1..=1440).contains(&min) || !choices.contains(&true) || (choices[2] && choices[3]) {
            return Err("请检查清理间隔和所选范围".into());
        }
        self.launch(
            wake,
            min,
            choices,
            Duration::from_secs(min as u64 * 60),
            cleanup,
        )
    }
    fn launch(
        &mut self,
        wake: Wake,
        min: u32,
        choices: [bool; 4],
        period: Duration,
        mut job: impl FnMut([bool; 4]) -> Result<Outcome, String> + Send + 'static,
    ) -> Result<(), String> {
        self.cancel();
        let (send, stop) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let gate = self.gate.clone();
        std::thread::Builder::new()
            .name("atlas-timer".into())
            .spawn(move || {
                run_interval(stop, period, || {
                    let result = match gate.try_lock() {
                        Ok(_guard) => job(choices).unwrap_or_else(|report| Outcome {
                            failed: true,
                            report,
                        }),
                        Err(_) => Outcome {
                            failed: false,
                            report: SKIPPED.into(),
                        },
                    };
                    let again = !result.failed;
                    if tx.send((Instant::now() + period, result)).is_err() {
                        return false;
                    }
                    wake();
                    again
                });
            })
            .map_err(|e| e.to_string())?;
        self.stop = Some(send);
        self.events = Some(rx);
        self.deadline = Some(Instant::now() + period);
        self.minutes = min;
        self.actions = choices;
        Ok(())
    }
}

pub(crate) fn timer_log(result: &Outcome) -> String {
    format!(
        "最近一次定时操作   {}\n{}",
        local_time(crate::snapshot::now(), false),
        result.report
    )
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
    fn interval_stops_and_validation() {
        let (tx, rx) = mpsc::channel();
        let mut rounds = 0;
        run_interval(rx, Duration::from_millis(3), || {
            rounds += 1;
            if rounds == 2 {
                tx.send(()).unwrap();
            }
            true
        });
        assert_eq!(rounds, 2);
        let (_keep, rx) = mpsc::channel::<()>();
        run_interval(rx, Duration::from_millis(2), || {
            rounds += 1;
            false
        });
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
        t.launch(wake, 1, options, Duration::from_millis(10), move |chosen| {
            assert_eq!(chosen, options);
            n += 1;
            if n == 2 {
                return Err("模拟权限不足".into());
            }
            Ok(Outcome {
                report: "模拟成功".into(),
                failed: false,
            })
        })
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
            report: "第一项  ·  系统已接受\n第二项  ·  拒绝访问\n\n可用内存  1 GiB\n变化 +0 B"
                .into(),
            failed: true,
        };
        assert!(outcome_notice(&partial).1.contains("拒绝访问"));
        let success = Outcome {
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
            report: SKIPPED.into(),
            failed: false,
        };
        assert!(skipped(&skipping));
        assert_eq!(
            outcome_notice(&skipping),
            ("定时清理已跳过".into(), SKIPPED.into())
        );

        let failed = Outcome {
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
            report: String::new(),
            failed: true,
        };
        assert_eq!(
            outcome_notice(&empty),
            ("定时清理失败".into(), "定时任务已停止。".into())
        );
    }
}
