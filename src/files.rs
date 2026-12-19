//! File-backed mappings visible through the Windows process APIs.
//!
//! "Mapped" counts committed portions of views. "Resident" counts valid virtual
//! pages in those portions, including private copy-on-write pages. "Shared" is
//! the shareable subset. A physical page may be counted in more than one view
//! and files only in the system cache are outside this measurement.

use std::{
    collections::HashMap,
    io,
    mem::{size_of, size_of_val},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};

use serde::{Deserialize, Serialize};
use windows_sys::Win32::{
    Foundation::{ERROR_FILE_INVALID, ERROR_INVALID_PARAMETER, GetLastError, HANDLE},
    Storage::FileSystem::QueryDosDeviceW,
    System::{
        Memory::{MEM_COMMIT, MEM_IMAGE, MEM_MAPPED, MEMORY_BASIC_INFORMATION, VirtualQueryEx},
        ProcessStatus::{
            K32EnumProcesses, K32GetMappedFileNameW, K32GetProcessImageFileNameW,
            K32QueryWorkingSetEx, PSAPI_WORKING_SET_EX_INFORMATION,
        },
        SystemInformation::{GetSystemInfo, SYSTEM_INFO},
        Threading::{OpenProcess, PROCESS_QUERY_INFORMATION},
    },
};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FileScan {
    pub scanned: u32,
    pub skipped: u32,
    /// Subset of scanned processes with incomplete region/working set queries.
    pub partial: u32,
    pub files: Vec<FileRow>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FileRow {
    pub path: String,
    pub mapped: u64,
    /// Committed bytes for which residency is unknown.
    #[serde(default)]
    pub unknown: u64,
    pub resident: u64,
    pub shared: u64,
    pub processes: Vec<Mapping>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Mapping {
    pub pid: u32,
    pub name: String,
    pub mapped: u64,
    /// Committed bytes for which residency is unknown.
    #[serde(default)]
    pub unknown: u64,
    pub resident: u64,
    pub shared: u64,
    pub views: u32,
    /// True if any view of this file in the process was an image section.
    pub image: bool,
}

/// Query metadata using only PROCESS_QUERY_INFORMATION. No page contents are
/// requested, no files are opened, and no privileges are enabled.
pub fn scan() -> Result<FileScan, String> {
    scan_selected(process_ids()?)
}

fn scan_selected(ids: impl IntoIterator<Item = u32>) -> Result<FileScan, String> {
    let mut system = SYSTEM_INFO::default();
    // SAFETY: system is a writable SYSTEM_INFO.
    unsafe { GetSystemInfo(&mut system) };
    if system.dwPageSize == 0 {
        return Err("无法读取系统页大小".into());
    }
    let mut scanner = Scanner {
        page: system.dwPageSize as usize,
        devices: devices(),
        text: vec![0; 32768],
        pages: vec![PSAPI_WORKING_SET_EX_INFORMATION::default(); 4096],
        rows: HashMap::new(),
    };
    let mut result = FileScan::default();
    for pid in ids {
        // SAFETY: OpenProcess takes only integer parameters. A non-null
        // result is exclusively owned until dropped, including early returns.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid) };
        if handle.is_null() {
            result.skipped += 1;
            continue;
        }
        let process = unsafe { OwnedHandle::from_raw_handle(handle) };
        let complete = scanner.inspect(&process, pid);
        result.scanned += 1;
        result.partial += u32::from(!complete);
    }
    if result.scanned == 0 {
        return Err("没有可查询的进程，请检查访问权限".into());
    }
    result.files = scanner.rows.into_values().collect();
    for row in &mut result.files {
        row.processes
            .sort_unstable_by_key(|p| (std::cmp::Reverse(p.resident), p.pid));
    }
    result.files.sort_unstable_by(|a, b| {
        b.resident
            .cmp(&a.resident)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(result)
}

fn process_ids() -> Result<Vec<u32>, String> {
    let mut ids = vec![0; 1024];
    let mut used = 0;
    loop {
        let size = size_of_val(ids.as_slice()) as u32;
        // SAFETY: size is the writable capacity in bytes. The growth limit
        // below keeps it well within a DWORD.
        if unsafe { K32EnumProcesses(ids.as_mut_ptr(), size, &mut used) } == 0 {
            return Err(format!("无法枚举进程（{}）", io::Error::last_os_error()));
        }
        if used < size {
            ids.truncate(used as usize / size_of::<u32>());
            ids.retain(|&id| id != 0); // Skip the idle pseudo-process.
            return Ok(ids);
        }
        if ids.len() >= 1 << 20 {
            return Err("进程数量超过扫描限制".into());
        }
        ids.resize(ids.len() * 2, 0);
    }
}

/// Query device aliases once. Keep the original NT path for unlettered
/// volumes, and match a full path component (Volume1 vs Volume10).
fn devices() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut buffer = [0u16; 1024];
    for c in b'A'..=b'Z' {
        let alias = [u16::from(c), u16::from(b':'), 0];
        // SAFETY: alias is NUL-terminated and the output length is in WCHARs.
        let n =
            unsafe { QueryDosDeviceW(alias.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
        if n != 0 {
            let len = buffer.iter().position(|&ch| ch == 0).unwrap_or(n as usize);
            out.push((
                String::from_utf16_lossy(&buffer[..len]),
                format!("{}:", c as char),
            ));
        }
    }
    out
}

fn display_path(path: String, devices: &[(String, String)]) -> String {
    for (prefix, drive) in devices {
        if let Some(tail) = path.strip_prefix(prefix)
            && tail.starts_with('\\')
        {
            return format!("{drive}{tail}");
        }
    }
    path
}

struct Scanner {
    page: usize,
    devices: Vec<(String, String)>,
    text: Vec<u16>,
    pages: Vec<PSAPI_WORKING_SET_EX_INFORMATION>,
    rows: HashMap<String, FileRow>,
}

/// One allocation may comprise many differently protected committed regions.
#[derive(Default)]
struct View {
    path: String,
    mapped: u64,
    unknown: u64,
    resident: u64,
    shared: u64,
    image: bool,
}

impl View {
    fn add_region(&mut self, bytes: u64, known: u64, resident: u64, shared: u64) {
        self.mapped += bytes;
        self.unknown += bytes - known;
        self.resident += resident;
        self.shared += shared;
    }

    fn record(self, rows: &mut HashMap<String, FileRow>, pid: u32, name: &str) {
        if self.mapped == 0 {
            return;
        }
        let row = rows.entry(self.path).or_insert_with_key(|path| FileRow {
            path: path.clone(),
            ..Default::default()
        });
        // Processing one PID at a time keeps all views of a file for a
        // process together, even when the views are far apart in memory.
        if row.processes.last().is_none_or(|last| last.pid != pid) {
            row.processes.push(Mapping {
                pid,
                name: name.to_owned(),
                ..Default::default()
            });
        }
        let entry = row.processes.last_mut().unwrap();
        entry.image |= self.image;
        entry.views += 1;
        entry.mapped += self.mapped;
        entry.unknown += self.unknown;
        entry.resident += self.resident;
        entry.shared += self.shared;
        row.mapped += self.mapped;
        row.unknown += self.unknown;
        row.resident += self.resident;
        row.shared += self.shared;
    }
}

impl Scanner {
    fn inspect(&mut self, process: &OwnedHandle, pid: u32) -> bool {
        let handle = process.as_raw_handle();
        // SAFETY: process outlives the call and text holds the specified
        // number of UTF-16 code units. Query the name on the same handle to
        // avoid attributing data to the old owner of a reused PID.
        let len = unsafe {
            K32GetProcessImageFileNameW(handle, self.text.as_mut_ptr(), self.text.len() as u32)
        } as usize;
        let name = if len == 0 || len >= self.text.len() {
            format!("PID {pid}")
        } else {
            let path = String::from_utf16_lossy(&self.text[..len]);
            path.rsplit('\\').next().unwrap_or(&path).to_owned()
        };
        let mut complete = true;
        let mut address = 0usize;
        let mut base = None;
        let mut view: Option<View> = None;
        // A sparse file view can occupy terabytes of address space. Limit
        // the cost of per-page queries and flag the process as incomplete.
        let mut budget = (128u64 << 30) / self.page as u64;
        loop {
            let mut region = MEMORY_BASIC_INFORMATION::default();
            // SAFETY: address belongs to the queried process's virtual space.
            // Only the OS examines this value. region is a valid out buffer.
            let n =
                unsafe { VirtualQueryEx(handle, address as _, &mut region, size_of_val(&region)) };
            if n == 0 {
                // Passing the end of the user address space is normal.
                complete &= address != 0 && unsafe { GetLastError() } == ERROR_INVALID_PARAMETER;
                break;
            }
            let start = region.BaseAddress as usize;
            let Some(end) = start.checked_add(region.RegionSize) else {
                complete = false;
                break;
            };
            if end <= address || start != address {
                complete = false;
                break;
            }
            address = end;
            if region.State != MEM_COMMIT || !matches!(region.Type, MEM_IMAGE | MEM_MAPPED) {
                continue;
            }
            if base != Some(region.AllocationBase) {
                if let Some(prev) = view.take() {
                    prev.record(&mut self.rows, pid, &name);
                }
                base = Some(region.AllocationBase);
                // Regions with different protections can belong to a single
                // allocation. Only look up its file name once. Unnamed shared
                // memory (e.g. pagefile-backed sections) has no file path.
                // SAFETY: the address is an opaque input. The only writable
                // pointer is to our own buffer of the supplied length.
                let len = unsafe {
                    K32GetMappedFileNameW(
                        handle,
                        region.BaseAddress,
                        self.text.as_mut_ptr(),
                        self.text.len() as u32,
                    )
                } as usize;
                if len > 0 && len < self.text.len() {
                    let path = String::from_utf16_lossy(&self.text[..len]);
                    view = Some(View {
                        path: display_path(path, &self.devices),
                        image: region.Type == MEM_IMAGE,
                        ..Default::default()
                    });
                } else if len != 0
                    || region.Type == MEM_IMAGE
                    || unsafe { GetLastError() } != ERROR_FILE_INVALID
                {
                    complete = false;
                }
            }
            let Some(current) = &mut view else { continue };
            let count = region.RegionSize / self.page;
            let query = (count as u64).min(budget);
            budget -= query;
            let (known, resident, shared) = self.residency(handle, start, query as usize);
            let bytes = region.RegionSize as u64;
            complete &= known == bytes;
            current.add_region(bytes, known, resident, shared);
        }
        if let Some(last) = view {
            last.record(&mut self.rows, pid, &name);
        }
        complete
    }

    /// Query in bounded batches so one large mapping cannot inflate working
    /// memory. PSAPI_WORKING_SET_EX_BLOCK bit 0 is Valid and bit 15 is Shared.
    fn residency(&mut self, handle: HANDLE, mut addr: usize, mut count: usize) -> (u64, u64, u64) {
        let mut known = 0;
        let (mut valid, mut shareable) = (0, 0);
        while count != 0 {
            let len = count.min(self.pages.len());
            let pages = &mut self.pages[..len];
            for item in &mut *pages {
                item.VirtualAddress = addr as _;
                addr += self.page;
            }
            // SAFETY: pages is aligned and initialized, length is bounded by
            // 4096 entries. No remote address is dereferenced by this app.
            let ok = unsafe {
                K32QueryWorkingSetEx(handle, pages.as_mut_ptr().cast(), size_of_val(pages) as u32)
            };
            count -= len;
            if ok == 0 {
                continue;
            }
            known += len as u64 * self.page as u64;
            for item in pages {
                // SAFETY: the query succeeded and the Flags member spans the union.
                let flags = unsafe { item.VirtualAttributes.Flags };
                valid += (flags & 1) as u64;
                shareable += u64::from(flags & 0x8001 == 0x8001);
            }
        }
        (
            known,
            valid * self.page as u64,
            shareable * self.page as u64,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_device_on_component_boundaries() {
        let drives = [(r"\Device\HarddiskVolume1".to_owned(), "C:".to_owned())];
        assert_eq!(
            display_path(r"\Device\HarddiskVolume1\目录\文件.dll".into(), &drives),
            r"C:\目录\文件.dll"
        );
        let other = r"\Device\HarddiskVolume10\other.dll";
        assert_eq!(display_path(other.into(), &drives), other);
    }

    #[test]
    fn unavailable_batches_preserve_mapping_and_known_bytes() {
        let mut rows = HashMap::new();
        for (pid, known) in [(1, 4096), (2, 0)] {
            let mut view = View {
                path: "a.dll".into(),
                ..Default::default()
            };
            view.add_region(8192, known, known, 0);
            view.record(&mut rows, pid, "a.exe");
        }
        let row = &rows["a.dll"];
        assert_eq!(
            (row.mapped, row.unknown, row.resident),
            (16384, 12288, 4096)
        );
        assert_eq!(row.processes[1].unknown, row.processes[1].mapped);
    }

    #[test]
    fn aggregates_views_separately_by_process() {
        let mut rows = HashMap::new();
        for (pid, image) in [(7, false), (7, true), (9, false)] {
            View {
                path: "same.dll".into(),
                mapped: 12288,
                unknown: 0,
                resident: 8192,
                shared: 4096,
                image,
            }
            .record(&mut rows, pid, "test.exe");
        }
        let row = &rows["same.dll"];
        assert_eq!(row.processes.len(), 2);
        assert_eq!(row.processes[0].views, 2);
        assert!(row.processes[0].image && !row.processes[1].image);
        assert_eq!(row.processes[0].resident, 16384);
        assert_eq!(
            (row.mapped, row.resident, row.shared),
            (36864, 24576, 12288)
        );
    }

    #[test]
    fn finds_own_resident_image_and_skips_invalid_pid() {
        let pid = std::process::id();
        assert!(process_ids().unwrap().contains(&pid));
        let scan = scan_selected([0, pid]).unwrap();
        assert_eq!((scan.scanned, scan.skipped), (1, 1));
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_lowercase();
        assert!(scan.files.iter().any(|r| {
            r.path.to_lowercase().ends_with(&name)
                && r.resident > 0
                && r.processes[0].pid == pid
                && r.processes[0].image
        }));
        for row in &scan.files {
            assert_eq!(row.processes.len(), 1);
            let p = &row.processes[0];
            assert_eq!(
                (row.mapped, row.resident, row.shared),
                (p.mapped, p.resident, p.shared)
            );
            assert!(p.views > 0 && p.mapped >= p.resident && p.resident >= p.shared);
        }
        assert!(
            scan.files
                .windows(2)
                .all(|w| w[0].resident >= w[1].resident)
        );
    }
}
