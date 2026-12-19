//! Per-process differences for live baselines and pairs of saved samples.
use crate::{
    core::{Process, Sample},
    model::{Cell, Cell::*, Table},
    snapshot::Snapshot,
};
use std::{collections::HashMap, path::PathBuf, sync::Arc};

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Filter {
    #[default]
    All,
    Growing,
    Started,
    Running,
    Exited,
}

impl Filter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Growing,
        Self::Started,
        Self::Running,
        Self::Exited,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Growing => "工作集增长",
            Self::Started => "新启动",
            Self::Running => "持续运行",
            Self::Exited => "已退出",
        }
    }
    pub fn sort(self) -> (usize, bool) {
        (
            match self {
                Self::Growing => 3,
                Self::Exited => 7,
                _ => 2,
            },
            true,
        )
    }
}

#[derive(Clone, Copy)]
pub struct Row {
    pub key: (u32, u64),
    session: u32,
    state: Filter,
    growing: bool,
}

impl Row {
    fn matches(self, filter: Filter) -> bool {
        filter == Filter::All || self.state == filter || (filter == Filter::Growing && self.growing)
    }
}

impl Table {
    /// Counts follow the search and session filters, before applying the selected tab.
    pub fn filter_processes(
        &self,
        order: &mut Vec<usize>,
        hide_system: bool,
        filter: Filter,
    ) -> [usize; 5] {
        let mut counts = [0; 5];
        order.retain(|&id| {
            let row = self.processes[id];
            if hide_system && row.session == 0 {
                return false;
            }
            for (i, tab) in Filter::ALL.into_iter().enumerate() {
                counts[i] += usize::from(row.matches(tab));
            }
            row.matches(filter)
        });
        counts
    }

    pub fn add_processes(&mut self, current: &Sample, base: Option<&Sample>) {
        self.headers = vec![("进程名", 188.), ("PID", 80.), ("工作集", 116.)];
        if base.is_some() {
            self.headers.extend([
                ("工作集变化", 132.),
                ("状态", 100.),
                ("私有提交变化", 140.),
                ("私有工作集变化", 148.),
                ("基线工作集", 122.),
            ]);
        }
        self.headers.extend([
            ("私有工作集", 118.),
            ("私有提交", 116.),
            ("工作集峰值", 120.),
            ("缺页次数", 114.),
            ("线程", 76.),
            ("句柄", 82.),
            ("会话", 74.),
        ]);
        // A failed system process query yields an empty list, not a mass exit.
        if current.processes.is_empty() {
            return;
        }
        let key = |p: &Process| (p.pid, p.started);
        let mut old: HashMap<_, _> = base
            .into_iter()
            .flat_map(|s| &s.processes)
            .map(|p| (key(p), p))
            .collect();
        for p in &current.processes {
            let previous = old.remove(&key(p));
            let state = match (base, previous) {
                (None, _) => Filter::All,
                (_, Some(_)) => Filter::Running,
                _ => Filter::Started,
            };
            self.process_row(p, previous, state);
        }
        // Keep a deterministic order when many exits have the same sort key.
        if let Some(base) = base {
            for p in &base.processes {
                if old.contains_key(&key(p)) {
                    self.process_row(p, Some(p), Filter::Exited);
                }
            }
        }
    }

    fn process_row(&mut self, p: &Process, previous: Option<&Process>, state: Filter) {
        let exited = state == Filter::Exited;
        let live = |cell| if exited { Missing } else { cell };
        let mut cells = vec![
            Text(p.name.as_str().into()),
            Count(p.pid as u64),
            live(Bytes(p.working_set)),
        ];
        let mut search = format!("{} {}", p.name, p.pid);
        if state != Filter::All {
            let delta = |get: fn(&Process) -> u64| -> Cell {
                previous
                    .filter(|_| !exited)
                    .map_or(Missing, |q| Change(get(p) as i128 - get(q) as i128))
            };
            cells.extend([
                delta(|v| v.working_set),
                Text(state.label().into()),
                delta(|v| v.private_commit),
                delta(|v| v.private_ws),
                previous.map_or(Missing, |q| Bytes(q.working_set)),
            ]);
            search.push(' ');
            search.push_str(state.label());
        }
        cells.extend([
            live(Bytes(p.private_ws)),
            live(Bytes(p.private_commit)),
            live(Bytes(p.peak_ws)),
            live(Count(p.faults as u64)),
            live(Count(p.threads as u64)),
            live(Count(p.handles as u64)),
            Count(p.session as u64),
        ]);
        self.processes.push(Row {
            key: (p.pid, p.started),
            session: p.session,
            state,
            growing: !exited && previous.is_some_and(|q| p.working_set > q.working_set),
        });
        self.push(cells, search);
    }
}

/// Shares the live samples without serializing them or retaining scan data.
#[derive(Default)]
pub struct Recent {
    samples: std::collections::VecDeque<Arc<Sample>>,
    bytes: usize,
}

impl Recent {
    const LIMIT: usize = 8 * 1024 * 1024;

    fn cost(sample: &Sample) -> usize {
        size_of::<Sample>()
            + sample.processes.capacity() * size_of::<Process>()
            + sample
                .processes
                .iter()
                .map(|p| p.name.capacity())
                .sum::<usize>()
    }

    pub fn push(&mut self, sample: Arc<Sample>) {
        let now = sample.timestamp_ms;
        if self.samples.back().is_some_and(|s| s.timestamp_ms == now)
            && let Some(old) = self.samples.pop_back()
        {
            self.bytes -= Self::cost(&old);
        }
        if self.samples.back().is_some_and(|s| s.timestamp_ms > now) {
            *self = Self::default();
        }
        if !sample.processes.is_empty() {
            self.bytes += Self::cost(&sample);
            self.samples.push_back(sample);
        }
        while self.bytes > Self::LIMIT
            || self.samples.len() > 256
            || self
                .samples
                .front()
                .is_some_and(|s| now.saturating_sub(s.timestamp_ms) > 120_000)
        {
            if let Some(old) = self.samples.pop_front() {
                self.bytes -= Self::cost(&old);
            }
        }
    }

    pub fn process_history(&self, key: (u32, u64)) -> Vec<(u64, &Process)> {
        self.samples
            .iter()
            .filter_map(|sample| {
                sample
                    .processes
                    .iter()
                    .find(|p| (p.pid, p.started) == key)
                    .map(|p| (sample.timestamp_ms, p))
            })
            .collect()
    }

    pub fn samples(&self) -> impl Iterator<Item = &Arc<Sample>> {
        self.samples.iter()
    }

    pub fn find(&self, t: u64) -> Option<Arc<Sample>> {
        let index = self
            .samples
            .binary_search_by_key(&t, |s| s.timestamp_ms)
            .ok()?;
        self.samples.get(index).cloned()
    }
}

pub struct Pair {
    pub verified: bool,
    pub earlier: Arc<Sample>,
    pub later: Snapshot,
    pub path: PathBuf,
}

pub fn open_pair(paths: &[PathBuf]) -> Result<Pair, String> {
    let [a, b] = paths else {
        return Err("请选择两份 .ratlas 快照进行对比".into());
    };
    let read =
        |p: &PathBuf| Snapshot::open(p).map_err(|e| format!("无法打开 {}。{e}", p.display()));
    let first = read(a)?;
    let second = read(b)?;
    if matches!((first.boot_id,second.boot_id),(Some(a),Some(b)) if a!=b) {
        return Err("两份快照来自不同的开机环境，请选择同一台电脑同一次开机的快照。".into());
    }
    if first.system.processes.is_empty() || second.system.processes.is_empty() {
        return Err("快照缺少进程列表，无法对比".into());
    }
    let verified = first.boot_id.is_some() && second.boot_id.is_some();
    let (earlier, later, path) = match first.system.timestamp_ms.cmp(&second.system.timestamp_ms) {
        std::cmp::Ordering::Less => (first.system, second, b),
        std::cmp::Ordering::Greater => (second.system, first, a),
        std::cmp::Ordering::Equal => return Err("采集时间相同，请选择不同时间的快照".into()),
    };
    Ok(Pair {
        verified,
        earlier,
        later,
        path: path.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn process(pid: u32, started: u64, bytes: u64) -> Process {
        Process {
            pid,
            started,
            name: "demo.exe".into(),
            session: 1,
            working_set: bytes,
            private_ws: bytes / 2,
            private_commit: bytes * 2,
            ..Default::default()
        }
    }
    #[test]
    fn live_history_expires_and_respects_clock_resets() {
        let mut recent = Recent::default();
        for t in [5, 30, 120006] {
            recent.push(Arc::new(Sample {
                timestamp_ms: t,
                processes: vec![process(1, 1, 100)],
                ..Default::default()
            }));
        }
        assert!(recent.find(5).is_none());
        assert!(recent.find(30).is_some());
        recent.push(Arc::new(Sample::default()));
        assert!(recent.find(30).is_none());
        assert_eq!(recent.bytes, 0);
    }

    #[test]
    fn lifecycle_filters_deltas_and_export() {
        let old = Sample {
            processes: vec![process(1, 11, 80), process(2, 12, 40)],
            ..Default::default()
        };
        let new = Sample {
            processes: vec![process(1, 11, 100), process(2, 15, 50)],
            ..Default::default()
        };
        let mut t = Table::default();
        t.add_processes(&new, Some(&old));
        assert_eq!(t.rows[0][5].raw(), "40");
        assert_eq!(t.rows[0][6].raw(), "10");
        assert_eq!(t.rows[1][3].raw(), "");
        assert_eq!(t.rows[2][2].raw(), "");
        assert_eq!(t.rows[2][7].raw(), "40");
        assert_eq!(t.order("", (3, false), None), [0, 1, 2]);
        for (tab, expected) in [
            (Filter::Growing, 0),
            (Filter::Running, 0),
            (Filter::Started, 1),
            (Filter::Exited, 2),
        ] {
            let mut order = t.order("demo", tab.sort(), None);
            assert_eq!(t.filter_processes(&mut order, false, tab), [3, 1, 1, 1, 1]);
            assert_eq!(order, [expected]);
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("changes.csv");
        t.export(&[2], &file).unwrap();
        let text = std::fs::read_to_string(file).unwrap();
        assert!(text.contains("已退出") && text.contains("私有提交变化 (B)"));
        assert!(!text.contains("新启动"));
        let mut empty = Table::default();
        empty.add_processes(&Sample::default(), Some(&old));
        assert!(empty.rows.is_empty());
    }

    #[test]
    fn compare_sorts_captures_by_time_and_rejects_invalid_pairs() {
        let dir = tempfile::tempdir().unwrap();
        let files = [
            dir.path().join("late.ratlas"),
            dir.path().join("early.ratlas"),
        ];
        for (path, timestamp_ms) in files.iter().zip([2000, 1000]) {
            let mut s = Snapshot::default();
            s.update(Sample {
                page_size: 4096,
                total: 8192,
                timestamp_ms,
                processes: vec![process(1, 11, 80)],
                ..Default::default()
            });
            s.save(path).unwrap();
        }
        let pair = open_pair(&files).unwrap();
        assert_eq!(pair.earlier.timestamp_ms, 1000);
        assert_eq!(pair.later.system.timestamp_ms, 2000);
        assert_eq!(pair.path, files[0]);
        assert!(open_pair(&files[..1]).is_err());
        assert!(open_pair(&[files[1].clone(), files[1].clone()]).is_err());
    }
}
