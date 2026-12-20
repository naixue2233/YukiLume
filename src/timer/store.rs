//! Machine-local schedule. Never carry cleanup consent through settings imports.
use super::{Outcome, skipped};
use crate::snapshot::{atomic_write, local_time, now};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

const VERSION: u32 = 1;
const LIMIT: u64 = 64 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Plan {
    version: u32,
    pub enabled: bool,
    pub minutes: u32,
    // Version 1 uses the order in maintenance::Action::ALL.
    pub actions: [bool; 4],
    pub next_run_ms: Option<u64>,
    pub last_run_ms: Option<u64>,
    pub completed: [bool; 4],
    pub last_failed: bool,
    pub report: String,
    pub last_skip_ms: Option<u64>,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            version: VERSION,
            enabled: false,
            minutes: 15,
            actions: [false; 4],
            next_run_ms: None,
            last_run_ms: None,
            completed: [false; 4],
            last_failed: false,
            report: String::new(),
            last_skip_ms: None,
        }
    }
}

impl Plan {
    pub fn valid_choices(minutes: u32, actions: [bool; 4]) -> bool {
        (1..=1440).contains(&minutes) && actions.contains(&true) && !(actions[2] && actions[3])
    }

    fn valid(&self) -> bool {
        self.version == VERSION
            && self.report.len() <= 16 * 1024
            && Self::valid_choices(self.minutes, self.actions)
            && self.enabled == self.next_run_ms.is_some()
            && self.next_run_ms != Some(0)
            && !(self.completed[2] && self.completed[3])
    }

    pub fn interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.minutes) * 60)
    }

    pub fn resume_delay(&self, time: u64) -> Duration {
        let remaining =
            Duration::from_millis(self.next_run_ms.unwrap_or_default().saturating_sub(time));
        // Never replay missed operations or wait longer than a period after clock rollback.
        if remaining.is_zero() || remaining > self.interval() {
            self.interval()
        } else {
            remaining
        }
    }

    pub fn set_enabled(&mut self, on: bool, time: u64) {
        self.enabled = on;
        self.next_run_ms = on.then(|| time.saturating_add(self.interval().as_millis() as u64));
    }

    pub fn record(&mut self, result: &Outcome, time: u64) {
        if skipped(result) {
            self.last_skip_ms = Some(time);
        } else {
            self.last_run_ms = Some(time);
            self.last_skip_ms = None;
            self.report.clone_from(&result.report);
            self.completed = result.completed;
            self.last_failed = result.failed;
        }
        self.set_enabled(!result.failed, time);
    }

    pub fn log(&self) -> String {
        let mut text = String::new();
        if let Some(at) = self.last_skip_ms {
            text = format!(
                "最近跳过   {}\n{}\n\n",
                local_time(at, true),
                super::SKIPPED
            );
        }
        if let Some(at) = self.last_run_ms {
            text.push_str(&format!(
                "最近一次定时清理   {}\n{}",
                local_time(at, true),
                self.report
            ));
        }
        text
    }
}

pub(super) struct Store {
    path: PathBuf,
    // Atomic replacement changes the JSON file. Lock a separate file instead.
    _owner: File,
    pub plan: Plan,
    pub revision: u64,
}

fn storage_error(e: io::Error) -> String {
    format!("无法读写定时清理状态，请检查配置目录权限和磁盘空间。{e}")
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        fs::create_dir_all(path.parent().ok_or("定时清理配置路径无效")?).map_err(storage_error)?;
        let owner = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path.with_extension("lock"))
            .map_err(storage_error)?;
        owner
            .try_lock()
            .map_err(|_| "其他窗口正在管理定时清理，或当前账户无法锁定状态文件。")?;
        let plan = match File::open(path) {
            Ok(file) => {
                let mut data = Vec::new();
                file.take(LIMIT + 1)
                    .read_to_end(&mut data)
                    .map_err(storage_error)?;
                let object = serde_json::from_slice::<serde_json::Value>(&data).ok();
                if object
                    .as_ref()
                    .and_then(|v| v.get("version"))
                    .and_then(|v| v.as_u64())
                    .is_some_and(|version| version != VERSION as u64)
                {
                    return Err("定时清理状态版本不受支持，已保留原文件并停止恢复。".into());
                }
                let decoded = serde_json::from_slice::<Plan>(&data).ok();
                let Some(plan) = decoded.filter(|p| data.len() <= LIMIT as usize && p.valid())
                else {
                    let backup = path.with_extension(format!("corrupt-{}.json", now()));
                    if backup.exists() {
                        return Err("定时清理状态损坏，备份文件已存在。".into());
                    }
                    fs::rename(path, backup).map_err(storage_error)?;
                    return Err("定时清理状态损坏，已停用并备份原文件。".into());
                };
                plan
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Plan::default(),
            Err(e) => return Err(storage_error(e)),
        };
        Ok(Self {
            path: path.to_owned(),
            _owner: owner,
            plan,
            revision: 0,
        })
    }

    pub fn save(&mut self, plan: Plan) -> Result<(), String> {
        if !plan.valid() {
            return Err("定时清理配置无效，已停止保存。".into());
        }
        atomic_write(&self.path, |out| {
            Ok(serde_json::to_writer_pretty(out, &plan)?)
        })
        .map_err(storage_error)?;
        self.plan = plan;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rule() -> Plan {
        let mut plan = Plan {
            minutes: 5,
            actions: [true, false, false, true],
            ..Plan::default()
        };
        plan.set_enabled(true, 100_000);
        plan
    }
    #[test]
    fn resumes_remaining_interval_and_never_catches_up_missed_rounds() {
        let plan = rule();
        assert_eq!(plan.resume_delay(310_000), Duration::from_secs(90));
        for time in [400_000, 10_000_000, 500] {
            assert_eq!(plan.resume_delay(time), Duration::from_secs(300));
        }
    }
    #[test]
    fn last_completed_items_survive_a_skipped_round() {
        let mut plan = rule();
        plan.record(
            &Outcome {
                completed: plan.actions,
                report: "已完成".into(),
                failed: false,
            },
            400_000,
        );
        plan.record(
            &Outcome {
                report: super::super::SKIPPED.into(),
                ..Default::default()
            },
            700_000,
        );
        assert_eq!(plan.last_run_ms, Some(400_000));
        assert_eq!(plan.next_run_ms, Some(1_000_000));
        assert_eq!(plan.completed, plan.actions);
        assert!(plan.enabled && plan.log().contains("已完成") && plan.log().contains("跳过"));
    }
    #[test]
    fn broken_or_excessive_state_is_preserved_but_never_executed() {
        let mut invalid = rule();
        invalid.actions = [false, false, true, true];
        let mut invalid_interval = rule();
        invalid_interval.minutes = 0;
        for data in [
            vec![b'{'],
            vec![0; LIMIT as usize + 1],
            serde_json::to_vec(&invalid).unwrap(),
            serde_json::to_vec(&invalid_interval).unwrap(),
            br#"{"version":1,"enabled":true}"#.to_vec(),
        ] {
            let d = tempfile::tempdir().unwrap();
            let path = d.path().join("auto-clean.json");
            fs::write(&path, &data).unwrap();
            assert!(Store::open(&path).is_err());
            assert!(!path.exists());
            let backup = fs::read_dir(d.path())
                .unwrap()
                .flatten()
                .find(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
                .unwrap();
            assert_eq!(fs::read(backup.path()).unwrap(), data);
            assert!(!Store::open(&path).unwrap().plan.enabled);
        }
    }
}
