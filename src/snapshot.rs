//! Versioned offline captures. Keep the millions of page tags out of JSON and
//! compress them as a byte stream. No executable state is restored from disk.
use crate::{
    core::Sample,
    files::FileScan,
    physical::{self, Physical},
};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Timed<T> {
    pub at: u64,
    pub data: T,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<[u8; 16]>,
    pub system: Arc<Sample>,
    pub history: Vec<(u64, u64)>,
    #[serde(default)]
    pub trends: Vec<(u64, [u64; 5])>,
    // Older v1 captures have no gap information. Preserve their measured zeroes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub standby_gaps: Vec<u64>,
    pub physical: Option<Arc<Timed<Physical>>>,
    pub files: Option<Arc<Timed<FileScan>>>,
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
pub fn local_time(ms: u64, date: bool) -> String {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    let t = ms.saturating_mul(10000).saturating_add(116444736000000000);
    let ft = FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut d = SYSTEMTIME::default();
    // SAFETY: all pointers refer to valid Windows time structs; null selects the local time zone.
    if unsafe {
        FileTimeToSystemTime(&ft, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut d) == 0
    } {
        return "—".into();
    }
    let time = format!("{:02}:{:02}:{:02}", d.wHour, d.wMinute, d.wSecond);
    if date {
        format!("{:04}-{:02}-{:02}  {time}", d.wYear, d.wMonth, d.wDay)
    } else {
        time
    }
}
const MAGIC: &[u8; 8] = b"RATLAS01";
const MAX_JSON: usize = 64 << 20;
const MAX_PAGES: usize = 256 << 20;
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "文件不是有效的 YukiLume v1 快照，或数据超出限制",
    )
}
pub fn atomic_write(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut out = BufWriter::new(&mut temp);
        write(&mut out)?;
        out.flush()?;
    }
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
impl Snapshot {
    pub fn update(&mut self, s: Sample) {
        if self.history.last().is_some_and(|x| x.0 > s.timestamp_ms) {
            self.history.clear()
        }
        self.history
            .retain(|x| x.0 != s.timestamp_ms && s.timestamp_ms.saturating_sub(x.0) <= 120_000);
        self.history
            .push((s.timestamp_ms, s.total.saturating_sub(s.available)));
        if self.history.len() > 256 {
            self.history.remove(0);
        }
        if self.trends.last().is_some_and(|e| e.0 > s.timestamp_ms) {
            self.trends.clear();
            self.standby_gaps.clear();
        }
        self.trends
            .retain(|e| e.0 != s.timestamp_ms && s.timestamp_ms.saturating_sub(e.0) <= 60_000);
        self.trends.push((s.timestamp_ms, metrics(&s)));
        if self.trends.len() > 128 {
            self.trends.remove(0);
        }
        let earliest = self.trends[0].0;
        self.standby_gaps
            .retain(|&t| t >= earliest && t != s.timestamp_ms);
        if s.lists.is_none() {
            self.standby_gaps.push(s.timestamp_ms);
        }
        self.system = Arc::new(s);
    }
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_vec(self)?;
        let pages = self
            .physical
            .as_ref()
            .map_or(&[][..], |s| s.data.pages.as_slice());
        if json.len() > MAX_JSON || pages.len() > MAX_PAGES {
            return Err(io::Error::other("快照超出容量限制"));
        }
        atomic_write(path, |out| {
            out.write_all(MAGIC)?;
            let mut gz = GzEncoder::new(out, Compression::fast());
            gz.write_all(&(json.len() as u32).to_le_bytes())?;
            gz.write_all(&(pages.len() as u32).to_le_bytes())?;
            gz.write_all(&json)?;
            gz.write_all(pages)?;
            gz.finish()?;
            Ok(())
        })
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut f = BufReader::new(File::open(path)?);
        let mut buf = [0; 8];
        f.read_exact(&mut buf)?;
        if &buf != MAGIC {
            return Err(invalid());
        }
        let mut gz = GzDecoder::new(f);
        gz.read_exact(&mut buf)?;
        let size = u32::from_le_bytes(buf[0..4].try_into().unwrap()) as usize;
        let n = u32::from_le_bytes(buf[4..8].try_into().unwrap()) as usize;
        if size > MAX_JSON || n > MAX_PAGES {
            return Err(invalid());
        }
        let mut json = vec![0; size];
        gz.read_exact(&mut json)?;
        let mut snap: Snapshot = serde_json::from_slice(&json)?;
        let s = &snap.system;
        if s.page_size != 4096
            || s.total == 0
            || s.available > s.total
            || snap.history.len() > 256
            || snap.trends.len() > 128
            || snap.standby_gaps.len() > 128
            || !snap.standby_gaps.windows(2).all(|w| w[0] < w[1])
            || !snap.trends.windows(2).all(|w| w[0].0 <= w[1].0)
            || !snap.history.windows(2).all(|w| w[0].0 <= w[1].0)
        {
            return Err(invalid());
        }
        if let Some(scan) = &snap.files {
            if scan.data.partial > scan.data.scanned {
                return Err(invalid());
            }
            let mut expanded = 0usize;
            for file in &scan.data.files {
                expanded =
                    expanded.saturating_add(file.path.len().saturating_mul(file.processes.len()));
                if expanded > 128 << 20
                    || file.shared > file.resident
                    || file.unknown > file.mapped
                    || file.resident > file.mapped - file.unknown
                    || file.processes.iter().any(|m| {
                        m.shared > m.resident
                            || m.unknown > m.mapped
                            || m.resident > m.mapped - m.unknown
                    })
                {
                    return Err(invalid());
                }
            }
        }
        if let Some(o) = &mut snap.physical {
            let p = &mut Arc::make_mut(o).data;
            if p.page_size != 4096 || !physical::valid_ranges(&p.ranges) {
                return Err(invalid());
            }
            let total: u64 = p.ranges.iter().map(|r| r.pages).sum();
            if n != 0 && total != n as u64 {
                return Err(invalid());
            }
            p.pages.resize(n, 0);
            gz.read_exact(&mut p.pages)?;
            let mut counts = [[0u64; 8]; 16];
            for &v in &p.pages {
                counts[physical::usage(v)][physical::list(v)] += 1;
            }
            if counts != p.counts {
                return Err(invalid());
            }
        } else if n != 0 {
            return Err(invalid());
        }
        if gz.read(&mut buf)? != 0 {
            return Err(invalid());
        }
        Ok(snap)
    }
}
pub fn metrics(s: &Sample) -> [u64; 5] {
    [
        s.total.saturating_sub(s.available),
        s.commit,
        s.cache,
        s.lists.as_ref().map_or(0, |l| l.standby_total()),
        s.paged_pool.saturating_add(s.nonpaged_pool),
    ]
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("测试.ratlas");
        let mut s = Snapshot::default();
        s.update(Sample {
            total: 8192,
            available: 4096,
            page_size: 4096,
            ..Default::default()
        });
        let mut counts = [[0; 8]; 16];
        counts[0][6] = 1;
        counts[1][2] = 1;
        s.physical = Some(Arc::new(Timed {
            at: 123,
            data: Physical {
                page_size: 4096,
                ranges: vec![physical::Range {
                    start: 4096,
                    pages: 2,
                }],
                counts,
                pages: vec![0x60, 0x21],
                warning: None,
            },
        }));
        s.save(&file).unwrap();
        let saved = Snapshot::open(&file).unwrap();
        assert_eq!(saved.physical.unwrap().data.pages, [0x60, 0x21]);
        let mut v = std::fs::read(&file).unwrap();
        v.pop();
        std::fs::write(&file, v).unwrap();
        assert!(Snapshot::open(&file).is_err());
        std::fs::write(&file, "invalid!").unwrap();
        assert!(Snapshot::open(&file).is_err());
    }
}
