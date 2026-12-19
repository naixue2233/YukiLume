use crate::{
    core::Sample,
    physical::{self, LISTS, USES},
    snapshot::{Snapshot, atomic_write},
};
use serde::{Deserialize, Serialize};
use std::{
    cmp::Ordering,
    io::{self, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU16, Ordering as AtomicOrdering},
    },
};

/// UI font/icon scale in percent, set from the saved `font_scale` preference.
static FONT_SCALE: AtomicU16 = AtomicU16::new(100);

pub fn set_font_scale(percent: u16) {
    FONT_SCALE.store(percent.clamp(85, 150), AtomicOrdering::Relaxed);
}

pub fn font_scale() -> f32 {
    FONT_SCALE.load(AtomicOrdering::Relaxed) as f32 / 100.0
}

/// Scale a typographic/icon size (px at 100%). Layout widths, padding, and
/// table row heights stay in fixed logical pixels so the window does not jump
/// around when the font size changes.
pub fn font_px(size: f32) -> gpui_kit::Pixels {
    gpui_kit::px(size * font_scale())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    #[default]
    Overview,
    Processes,
    Priority,
    Usage,
    Pages,
    Ranges,
    Files,
    Details,
}
impl View {
    pub const ALL: [Self; 8] = [
        Self::Processes,
        Self::Overview,
        Self::Priority,
        Self::Usage,
        Self::Pages,
        Self::Ranges,
        Self::Files,
        Self::Details,
    ];
    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => "内存概览",
            Self::Processes => "进程",
            Self::Priority => "备用优先级",
            Self::Usage => "用途统计",
            Self::Pages => "物理页",
            Self::Ranges => "物理范围",
            Self::Files => "文件汇总",
            Self::Details => "映射明细",
        }
    }
    pub fn physical(self) -> bool {
        matches!(self, Self::Usage | Self::Pages | Self::Ranges)
    }
    pub fn files(self) -> bool {
        matches!(self, Self::Files | Self::Details)
    }
    pub fn sort(self) -> (usize, bool) {
        match self {
            Self::Processes => (2, true),
            Self::Files | Self::Usage => (1, true),
            Self::Details => (3, true),
            _ => (0, false),
        }
    }
}
pub fn fraction(value: u64, total: u64) -> f32 {
    (value as f64 / total.max(1) as f64).clamp(0., 1.) as f32
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitStyle {
    /// 1024-based units with IEC names (KiB, MiB, GiB).
    #[default]
    Iec,
    /// 1024-based units with the familiar Windows names (KB, MB, GB).
    Traditional,
    /// 1000-based decimal units (KB, MB, GB).
    Si,
}

static UNIT_STYLE: AtomicU8 = AtomicU8::new(0);

pub fn set_unit_style(style: UnitStyle) {
    let value = match style {
        UnitStyle::Iec => 0,
        UnitStyle::Traditional => 1,
        UnitStyle::Si => 2,
    };
    UNIT_STYLE.store(value, AtomicOrdering::Relaxed);
}

pub fn unit_style() -> UnitStyle {
    match UNIT_STYLE.load(AtomicOrdering::Relaxed) {
        1 => UnitStyle::Traditional,
        2 => UnitStyle::Si,
        _ => UnitStyle::Iec,
    }
}

pub fn size(n: u64) -> String {
    size_in(n, unit_style())
}

pub fn size_in(n: u64, style: UnitStyle) -> String {
    if n == 0 {
        return "0 B".into();
    }
    let mut val = n as f64;
    let mut unit = 0;
    let base = if style == UnitStyle::Si { 1000. } else { 1024. };
    while val >= base && unit < 4 {
        val /= base;
        unit += 1;
    }
    let u = match style {
        UnitStyle::Iec => ["B", "KiB", "MiB", "GiB", "TiB"][unit],
        UnitStyle::Traditional | UnitStyle::Si => ["B", "KB", "MB", "GB", "TB"][unit],
    };
    if unit <= 1 || style == UnitStyle::Si {
        if unit >= 2 {
            return format!("{val:.1} {u}");
        }
        format!("{val:.0} {u}")
    } else if unit == 2 {
        format!("{val:.1} {u}")
    } else {
        format!("{val:.2} {u}")
    }
}

/// Applies the "hide system processes" preference to an already sorted
/// process-table order. Session 0 contains Windows' own services and kernel
/// processes; keeping this as a post-filter preserves row indices for every
/// other table and selection path.
pub fn visible_processes(order: Vec<usize>, processes: &[crate::core::Process]) -> Vec<usize> {
    order
        .into_iter()
        .filter(|&id| processes.get(id).is_some_and(|p| p.session != 0))
        .collect()
}
pub fn number(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(c)
    }
    out
}
#[derive(Clone)]
pub enum Cell {
    Text(Arc<str>),
    Bytes(u64),
    LowerBound(u64),
    Unknown,
    Count(u64),
    Address(u64),
    Ratio(f32),
    Change(i128),
    Missing,
}
use Cell::*;
impl Cell {
    fn measured(value: u64, mapped: u64, unknown: u64) -> Self {
        if unknown == 0 {
            Bytes(value)
        } else if unknown == mapped {
            Unknown
        } else {
            LowerBound(value)
        }
    }
    fn text(s: &str) -> Self {
        Text(s.into())
    }
    pub fn display(&self) -> String {
        match self {
            Text(s) => s.to_string(),
            Bytes(n) => size(*n),
            LowerBound(n) => format!("≥ {}", size(*n)),
            Unknown => "未知".into(),
            Count(n) => number(*n),
            Address(a) => format!("0x{a:010X}"),
            Ratio(r) => format!("{:.1}%", r * 100.),
            Change(n) => format!(
                "{}{}",
                if *n > 0 {
                    "+"
                } else if *n < 0 {
                    "−"
                } else {
                    ""
                },
                size(n.unsigned_abs() as u64)
            ),
            Missing => "—".into(),
        }
    }
    pub fn raw(&self) -> String {
        match self {
            Bytes(n) | LowerBound(n) | Count(n) => n.to_string(),
            Unknown => String::new(),
            Change(n) => n.to_string(),
            Missing => String::new(),
            _ => self.display(),
        }
    }
    fn cmp(&self, b: &Self) -> Ordering {
        match (self, b) {
            (Text(a), Text(b)) => a.cmp(b),
            (Bytes(a) | LowerBound(a), Bytes(b) | LowerBound(b)) | (Count(a), Count(b)) | (Address(a), Address(b)) => a.cmp(b),
            (Ratio(a), Ratio(b)) => a.total_cmp(b),
            (Change(a), Change(b)) => a.cmp(b),
            (Unknown, Unknown) => Ordering::Equal,
            (Unknown, _) => Ordering::Less,
            (_, Unknown) => Ordering::Greater,
            (Missing, Missing) => Ordering::Equal,
            (Missing, _) => Ordering::Less,
            (_, Missing) => Ordering::Greater,
            _ => Ordering::Equal,
        }
    }
}
#[derive(Clone, Default)]
pub struct Table {
    pub headers: Vec<(&'static str, f32)>,
    pub rows: Vec<Vec<Cell>>,
    pub search: Vec<String>,
}
pub const BATCH: usize = 512;
pub fn page_at(p: &physical::Physical, address: u64) -> Option<usize> {
    let mut offset = 0;
    for r in &p.ranges {
        if address >= r.start && address - r.start < r.pages * p.page_size {
            return Some((offset + (address - r.start) / p.page_size) as usize);
        }
        offset += r.pages;
    }
    None
}
impl Table {
    fn push(&mut self, row: Vec<Cell>, search: String) {
        debug_assert_eq!(row.len(), self.headers.len());
        self.search.push(search.to_lowercase());
        self.rows.push(row);
    }
    pub fn build(view: View, snap: &Snapshot, base: Option<&Sample>, batch: usize) -> Self {
        let mut t = Self::default();
        let sys = &snap.system;
        let text = Cell::text;
        match view {
            View::Overview => {
                t.headers = vec![("项目", 180.), ("大小", 150.)];
                for (name, n) in [
                    ("物理总量", sys.total),
                    ("已用", sys.total.saturating_sub(sys.available)),
                    ("可用", sys.available),
                    ("系统缓存", sys.cache),
                    ("已提交", sys.commit),
                    ("提交上限", sys.commit_limit),
                    ("提交峰值", sys.commit_peak),
                    ("分页池", sys.paged_pool),
                    ("非分页池", sys.nonpaged_pool),
                ] {
                    t.push(vec![text(name), Bytes(n)], name.into());
                }
                if let Some(l) = &sys.lists {
                    for (name, n) in [
                        ("备用", l.standby_total()),
                        ("空闲", l.free),
                        ("已清零", l.zeroed),
                        ("已修改", l.modified),
                        ("修改未写回", l.modified_no_write),
                        ("坏页", l.bad),
                    ] {
                        t.push(vec![text(name), Bytes(n)], name.into());
                    }
                }
            }
            View::Processes => {
                t.headers = vec![
                    ("进程名", 188.),
                    ("PID", 80.),
                    ("工作集", 116.),
                    ("私有工作集", 118.),
                    ("私有提交", 116.),
                    ("工作集峰值", 120.),
                    ("缺页次数", 114.),
                    ("线程", 76.),
                    ("句柄", 82.),
                    ("会话", 74.),
                ];
                if base.is_some() {
                    t.headers.insert(3, ("工作集变化", 132.));
                }
                let previous: std::collections::HashMap<_, _> = base
                    .into_iter()
                    .flat_map(|s| s.processes.iter())
                    .map(|p| ((p.pid, p.started), p.working_set))
                    .collect();
                for p in &sys.processes {
                    let mut row = vec![
                        text(&p.name),
                        Count(p.pid as u64),
                        Bytes(p.working_set),
                        Bytes(p.private_ws),
                        Bytes(p.private_commit),
                        Bytes(p.peak_ws),
                        Count(p.faults as u64),
                        Count(p.threads as u64),
                        Count(p.handles as u64),
                        Count(p.session as u64),
                    ];
                    if base.is_some() {
                        row.insert(
                            3,
                            previous.get(&(p.pid, p.started)).map_or(Missing, |old| {
                                Change(p.working_set as i128 - *old as i128)
                            }),
                        );
                    }
                    t.push(row, format!("{} {}", p.name, p.pid));
                }
            }
            View::Priority => {
                t.headers = vec![
                    ("优先级", 134.),
                    ("备用内存", 155.),
                    ("备用占比", 150.),
                    ("页数", 136.),
                    ("累计再利用", 158.),
                ];
                if let Some(l) = &sys.lists {
                    for i in 0..8 {
                        let value = l.standby[i];
                        t.push(
                            vec![
                                text(&format!("P{i}")),
                                Bytes(value),
                                Ratio(fraction(value, l.standby_total())),
                                Count(value / sys.page_size.max(1)),
                                Bytes(l.repurposed[i]),
                            ],
                            format!("P{i}"),
                        );
                    }
                }
            }
            View::Usage | View::Ranges | View::Pages => {
                let Some(scan) = &snap.physical else { return t };
                let p = &scan.data;
                if view == View::Ranges {
                    t.headers = vec![
                        ("起始物理地址", 175.),
                        ("结束地址（含）", 176.),
                        ("大小", 136.),
                        ("页面数", 125.),
                        ("占比", 128.),
                    ];
                    let total: u64 = p.ranges.iter().map(|r| r.pages).sum();
                    for r in &p.ranges {
                        let len = r.pages * p.page_size;
                        let end = r.start + len - 1;
                        t.push(
                            vec![
                                Address(r.start),
                                Address(end),
                                Bytes(len),
                                Count(r.pages),
                                Ratio(fraction(r.pages, total)),
                            ],
                            format!("{:X} {end:X}", r.start),
                        );
                    }
                } else if !p.pages.is_empty() && view == View::Usage {
                    t.headers = vec![("用途", 154.), ("合计", 118.), ("占比", 100.)];
                    const ORDER: [usize; 8] = [6, 2, 3, 4, 7, 0, 1, 5];
                    for i in ORDER {
                        t.headers.push((LISTS[i], if i == 4 { 128. } else { 110. }));
                    }
                    for (name, counts) in USES.iter().zip(p.counts.iter()) {
                        let n = counts.iter().sum::<u64>();
                        if n == 0 {
                            continue;
                        }
                        let mut row = vec![
                            text(name),
                            Bytes(n * p.page_size),
                            Ratio(fraction(n, p.pages.len() as u64)),
                        ];
                        for i in ORDER {
                            row.push(Bytes(counts[i] * p.page_size));
                        }
                        t.push(row, name.to_string());
                    }
                } else if view == View::Pages {
                    t.headers = vec![
                        ("物理地址", 178.),
                        ("页框号 PFN", 150.),
                        ("用途", 190.),
                        ("页面状态", 148.),
                        ("大小", 94.),
                    ];
                    let start = batch * BATCH;
                    for (i, &code) in p.pages.iter().enumerate().skip(start).take(BATCH) {
                        let Some(addr) = p.address(i) else { continue };
                        let usage = USES[physical::usage(code)];
                        let list = LISTS[physical::list(code)];
                        t.push(
                            vec![
                                Address(addr),
                                Count(addr / p.page_size),
                                text(usage),
                                text(list),
                                Bytes(p.page_size),
                            ],
                            format!("{addr:010x} {usage} {list}"),
                        );
                    }
                }
            }
            View::Files | View::Details => {
                let Some(scan) = &snap.files else { return t };
                if view == View::Files {
                    t.headers = vec![
                        ("文件", 219.),
                        ("驻留", 125.),
                        ("已提交映射", 125.),
                        ("可共享驻留", 125.),
                        ("进程数", 94.),
                        ("未查询驻留", 126.),
                        ("路径", 460.),
                    ];
                    for f in &scan.data.files {
                        let name = f.path.rsplit('\\').next().unwrap_or(&f.path);
                        t.push(
                            vec![
                                text(name),
                                Cell::measured(f.resident, f.mapped, f.unknown),
                                Bytes(f.mapped),
                                Cell::measured(f.shared, f.mapped, f.unknown),
                                Count(f.processes.len() as u64),
                                Bytes(f.unknown),
                                text(&f.path),
                            ],
                            f.path.clone(),
                        );
                    }
                } else {
                    t.headers = vec![
                        ("文件", 180.),
                        ("进程", 168.),
                        ("PID", 80.),
                        ("驻留", 116.),
                        ("已提交映射", 122.),
                        ("可共享驻留", 120.),
                        ("视图数", 86.),
                        ("类型", 80.),
                        ("未查询驻留", 126.),
                        ("路径", 448.),
                    ];
                    for f in &scan.data.files {
                        let name = text(f.path.rsplit('\\').next().unwrap_or(&f.path));
                        let path = text(&f.path);
                        for m in &f.processes {
                            t.push(
                                vec![
                                    name.clone(),
                                    text(&m.name),
                                    Count(m.pid as u64),
                                    Cell::measured(m.resident, m.mapped, m.unknown),
                                    Bytes(m.mapped),
                                    Cell::measured(m.shared, m.mapped, m.unknown),
                                    Count(m.views as u64),
                                    text(if m.image { "映像" } else { "数据" }),
                                    Bytes(m.unknown),
                                    path.clone(),
                                ],
                                format!("{} {} {}", f.path, m.name, m.pid),
                            );
                        }
                    }
                }
            }
        }
        t
    }
    pub fn order(&self, search: &str, sort: (usize, bool), exact: Option<&str>) -> Vec<usize> {
        let q = search.trim().to_lowercase();
        let terms: Vec<_> = q.split_whitespace().collect();
        let mut order: Vec<_> = (0..self.rows.len())
            .filter(|&i| {
                terms.iter().all(|part| self.search[i].contains(*part))
                    && exact.is_none_or(
                        |path| matches!(self.rows[i].last(),Some(Text(p)) if p.as_ref()==path),
                    )
            })
            .collect();
        if sort.0 < self.headers.len() {
            order.sort_by(|&a, &b| {
                let cmp = self.rows[a][sort.0].cmp(&self.rows[b][sort.0]);
                if sort.1 { cmp.reverse() } else { cmp }
            });
        }
        order
    }
    pub fn export(&self, indices: &[usize], path: &Path) -> io::Result<()> {
        atomic_write(path, |w| {
            w.write_all(b"\xef\xbb\xbf")?;
            for (i, (name, _)) in self.headers.iter().enumerate() {
                if i != 0 {
                    write!(w, ",")?;
                }
                let suffix = if self
                    .rows
                    .iter()
                    .take(64)
                    .any(|r| matches!(r[i], Bytes(_) | LowerBound(_) | Unknown | Change(_)))
                    || *name == "工作集变化"
                {
                    " (B)"
                } else {
                    ""
                };
                write!(w, "{name}{suffix}")?;
            }
            write!(w, "\r\n")?;
            for &index in indices {
                for (i, c) in self.rows[index].iter().enumerate() {
                    if i != 0 {
                        write!(w, ",")?;
                    }
                    let raw = c.raw();
                    if matches!(c, Text(_)) {
                        csv_text(w, &raw)?
                    } else {
                        write!(w, "{raw}")?
                    }
                }
                write!(w, "\r\n")?;
            }
            Ok(())
        })
    }
}
fn csv_text(w: &mut dyn Write, value: &str) -> io::Result<()> {
    let guard = if value.trim_start().starts_with(['=', '+', '-', '@'])
        || value.starts_with(['\t', '\r', '\n'])
    {
        "'"
    } else {
        ""
    };
    write!(w, "\"{guard}{}\"", value.replace('"', "\"\""))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_sort_and_pid_reuse() {
        use crate::core::Process;
        let mut snap = Snapshot::default();
        let mut base = Sample::default();
        for (pid, n) in [(7, 11), (8, 20)] {
            base.processes.push(Process {
                name: "测试A".into(),
                pid,
                working_set: n,
                started: 123,
                ..Default::default()
            });
        }
        let mut current = base.clone();
        current.processes[1].started += 1;
        current.processes[0].working_set += 3;
        snap.update(current);
        let t = Table::build(View::Processes, &snap, Some(&base), 0);
        assert_eq!(t.order("", (2, true), None), [1, 0]);
        assert_eq!(t.order("a 7", (2, true), None), [0]);
        assert!(matches!(t.rows[1][3], Missing));
        assert!(matches!(t.rows[0][3], Change(3)));
    }
    #[test]
    fn measured_bytes_distinguish_unknown_partial_and_zero() {
        assert_eq!(Cell::measured(0, 8192, 8192).raw(), "");
        assert_eq!(Cell::measured(0, 8192, 0).raw(), "0");
        assert_eq!(Cell::measured(4096, 8192, 4096).raw(), "4096");
        assert!(Cell::measured(4096, 8192, 4096).display().starts_with('≥'));
    }

    #[test]
    fn csv_is_safe() {
        let mut v = vec![];
        csv_text(&mut v, " =cmd,\"x\"").unwrap();
        assert_eq!(String::from_utf8(v).unwrap(), "\"' =cmd,\"\"x\"\"\"");
    }
    #[test]
    fn byte_units_follow_selected_style() {
        let gib = 1024 * 1024 * 1024;
        assert_eq!(size_in(0, UnitStyle::Iec), "0 B");
        assert_eq!(size_in(1023, UnitStyle::Iec), "1023 B");
        assert_eq!(size_in(1024, UnitStyle::Iec), "1 KiB");
        assert_eq!(size_in(3 * gib / 2, UnitStyle::Iec), "1.50 GiB");
        assert_eq!(size_in(3 * gib / 2, UnitStyle::Traditional), "1.50 GB");
        assert_eq!(size_in(3 * gib / 2, UnitStyle::Si), "1.6 GB");
        assert_eq!(size_in(16 * gib, UnitStyle::Si), "17.2 GB");
        assert_eq!(size_in(512 * 1024 * 1024, UnitStyle::Traditional), "512.0 MB");
        assert_eq!(size_in(512 * 1024 * 1024, UnitStyle::Si), "536.9 MB");
    }
    #[test]
    fn hidden_system_processes_keep_row_indices() {
        use crate::core::Process;
        let processes: Vec<Process> = [
            (1, 0, "System"),
            (2, 1, "app"),
            (3, 0, "Registry"),
            (4, 2, "other"),
        ]
        .into_iter()
        .map(|(pid, session, name)| Process {
            pid,
            name: name.into(),
            session,
            ..Default::default()
        })
        .collect();
        assert_eq!(
            visible_processes(vec![3, 0, 2, 1], &processes),
            [3, 1]
        );
    }
}
