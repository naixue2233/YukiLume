//! Read-only memory accounting. All sizes exposed to the UI are bytes.
//! System totals come from PSAPI. Native list and process queries are optional
//! so a Windows build that changes one of their layouts can still show totals.

use serde::{Deserialize, Serialize};
use std::{
    ffi::c_void,
    mem::{offset_of, size_of, size_of_val},
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sample {
    pub timestamp_ms: u64,
    pub total: u64,
    pub available: u64,
    pub commit: u64,
    pub commit_limit: u64,
    pub commit_peak: u64,
    /// System working set plus standby pages. Overlaps available memory.
    pub cache: u64,
    pub paged_pool: u64,
    pub nonpaged_pool: u64,
    pub page_size: u64,
    pub process_count: u32,
    pub thread_count: u32,
    pub handle_count: u32,
    pub lists: Option<PageLists>,
    pub processes: Vec<Process>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PageLists {
    pub zeroed: u64,
    pub free: u64,
    pub modified: u64,
    pub modified_no_write: u64,
    pub bad: u64,
    pub standby: [u64; 8],
    /// Cumulative per-priority counters, not a current allocation.
    pub repurposed: [u64; 8],
}

impl PageLists {
    pub fn standby_total(&self) -> u64 {
        self.standby.iter().copied().fold(0, u64::saturating_add)
    }

    fn available(&self) -> u64 {
        self.standby_total()
            .saturating_add(self.zeroed)
            .saturating_add(self.free)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    pub working_set: u64,
    pub private_ws: u64,
    pub private_commit: u64,
    pub peak_ws: u64,
    pub faults: u32,
    pub threads: u32,
    pub handles: u32,
    pub session: u32,
    /// Creation time in FILETIME units. Pair with PID to detect reused IDs.
    pub started: u64,
}

/// Whether the current process runs with an elevated (administrator) token.
pub fn elevated() -> bool {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    let mut token = std::ptr::null_mut();
    // SAFETY: the token handle is written on success and closed before return;
    // the elevation struct matches the requested information class.
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut size = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&mut elevation as *mut TOKEN_ELEVATION).cast(),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        ok != 0 && elevation.TokenIsElevated != 0
    }
}

pub fn sample() -> Result<Sample, String> {
    let mut info = PERFORMANCE_INFORMATION::default();
    let size = size_of_val(&info) as u32;
    // SAFETY: info is writable and size is its exact ABI size.
    if unsafe { GetPerformanceInfo(&mut info, size) } == 0 {
        return Err(format!(
            "无法读取系统内存统计（{}）",
            std::io::Error::last_os_error()
        ));
    }
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let page_size = info.PageSize as u64;
    let bytes = |pages: usize| (pages as u64).saturating_mul(page_size);
    let total = bytes(info.PhysicalTotal);
    if total == 0 || info.PhysicalAvailable > info.PhysicalTotal {
        return Err("系统返回的物理内存统计无效".into());
    }
    let mut warnings = Vec::new();
    let lists = read_page_lists(page_size, total)
        .map_err(|err| warnings.push(err))
        .ok();
    // Take the components and their sum from the same instant.
    let available = lists
        .as_ref()
        .map(PageLists::available)
        .unwrap_or_else(|| bytes(info.PhysicalAvailable));
    let processes = read_processes().unwrap_or_else(|err| {
        warnings.push(err);
        Vec::new()
    });
    Ok(Sample {
        timestamp_ms,
        total,
        available,
        commit: bytes(info.CommitTotal),
        commit_limit: bytes(info.CommitLimit),
        commit_peak: bytes(info.CommitPeak),
        cache: bytes(info.SystemCache),
        paged_pool: bytes(info.KernelPaged),
        nonpaged_pool: bytes(info.KernelNonpaged),
        page_size,
        process_count: info.ProcessCount,
        thread_count: info.ThreadCount,
        handle_count: info.HandleCount,
        lists,
        processes,
        warnings,
    })
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(
        class: u32,
        output: *mut c_void,
        size: u32,
        returned: *mut u32,
    ) -> i32;
}

/// Windows boot session GUID, shared across processes and unique per boot.
/// Unsupported versions leave the source unverified, just like older captures.
pub fn boot_id() -> Option<[u8; 16]> {
    static BOOT: std::sync::OnceLock<Option<[u8; 16]>> = std::sync::OnceLock::new();
    *BOOT.get_or_init(|| {
        let mut buf = [0u64; 4];
        let mut len = 0;
        // SystemBootEnvironmentInformation, BootIdentifier is the first GUID.
        let status = unsafe {
            NtQuerySystemInformation(
                90,
                buf.as_mut_ptr().cast(),
                size_of_val(&buf) as u32,
                &mut len,
            )
        };
        if status < 0 || len < 16 || (buf[0] == 0 && buf[1] == 0) {
            return None;
        }
        let mut id = [0; 16];
        id[..8].copy_from_slice(&buf[0].to_le_bytes());
        id[8..].copy_from_slice(&buf[1].to_le_bytes());
        Some(id)
    })
}

const SYSTEM_PROCESS_INFORMATION: u32 = 5;
const SYSTEM_MEMORY_LIST_INFORMATION: u32 = 80;
const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;
const STATUS_BUFFER_TOO_SMALL: u32 = 0xc000_0023;

// Native layout: https://ntdoc.m417z.com/system_memory_list_information
#[repr(C)]
#[derive(Default)]
struct RawLists {
    zeroed: usize,
    free: usize,
    modified: usize,
    modified_no_write: usize,
    bad: usize,
    standby: [usize; 8],
    repurposed: [usize; 8],
    modified_pagefile: usize,
}

fn read_page_lists(page_size: u64, total: u64) -> Result<PageLists, String> {
    let mut raw = RawLists::default();
    let mut returned = 0;
    // SAFETY: RawLists is aligned and all its fields accept any bit pattern.
    let status = unsafe {
        NtQuerySystemInformation(
            SYSTEM_MEMORY_LIST_INFORMATION,
            (&raw mut raw).cast(),
            size_of::<RawLists>() as u32,
            &mut returned,
        )
    };
    if status < 0 {
        return Err(format!("无法读取内存页列表（NTSTATUS 0x{status:08X}）"));
    }
    if (returned as usize) < offset_of!(RawLists, modified_pagefile) {
        return Err("系统返回的内存页列表不完整".into());
    }
    let bytes = |pages: usize| (pages as u64).saturating_mul(page_size);
    let lists = PageLists {
        zeroed: bytes(raw.zeroed),
        free: bytes(raw.free),
        modified: bytes(raw.modified),
        modified_no_write: bytes(raw.modified_no_write),
        bad: bytes(raw.bad),
        standby: raw.standby.map(bytes),
        repurposed: raw.repurposed.map(bytes),
    };
    if lists
        .available()
        .saturating_add(lists.modified)
        .saturating_add(lists.modified_no_write)
        > total
    {
        return Err("内存页列表与物理内存总量不符".into());
    }
    Ok(lists)
}

// Prefix through PrivatePageCount. The variable arrays following it are
// skipped using NextEntryOffset. See https://ntdoc.m417z.com/system_process_information
#[repr(C)]
struct ProcessHeader {
    next: u32,
    threads: u32,
    private_ws: u64,
    hard_faults: u32,
    peak_threads: u32,
    cycles: u64,
    started: u64,
    user_time: u64,
    kernel_time: u64,
    name_len: u16,
    name_capacity: u16,
    name_address: usize,
    base_priority: i32,
    pid: usize,
    parent: usize,
    handles: u32,
    session: u32,
    key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    faults: u32,
    peak_ws: usize,
    working_set: usize,
    pool_quotas: [usize; 4],
    pagefile: [usize; 2],
    private_commit: usize,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(offset_of!(ProcessHeader, name_address) == 64);
    assert!(offset_of!(ProcessHeader, pid) == 80);
    assert!(offset_of!(ProcessHeader, working_set) == 144);
    assert!(offset_of!(ProcessHeader, private_commit) == 200);
};

fn read_processes() -> Result<Vec<Process>, String> {
    // One query covers all processes, without opening process handles.
    let mut capacity: usize = 1024 * 1024;
    while capacity <= 128 * 1024 * 1024 {
        let mut buf = vec![0_u64; capacity.div_ceil(size_of::<u64>())];
        let mut returned = 0;
        // SAFETY: the initialized, 8-byte aligned backing allocation covers
        // capacity bytes, which is bounded below u32::MAX.
        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_INFORMATION,
                buf.as_mut_ptr().cast(),
                capacity as u32,
                &mut returned,
            )
        };
        let len = returned as usize;
        if matches!(
            status as u32,
            STATUS_INFO_LENGTH_MISMATCH | STATUS_BUFFER_TOO_SMALL
        ) {
            // More processes or threads may appear between retries.
            capacity = (capacity * 2).max(len.saturating_add(64 * 1024));
            continue;
        }
        if status < 0 {
            return Err(format!("无法读取进程列表（NTSTATUS 0x{status:08X}）"));
        }
        if len > capacity {
            return Err("进程列表长度异常".into());
        }
        // SAFETY: the buffer is initialized and was checked to span len bytes.
        let data = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), len) };
        return parse_processes(data);
    }
    Err("进程列表过大，暂时无法读取".into())
}

fn parse_processes(mut data: &[u8]) -> Result<Vec<Process>, String> {
    let mut result = Vec::new();
    loop {
        if data.len() < size_of::<ProcessHeader>() {
            return Err("系统返回的进程记录不完整".into());
        }
        // SAFETY: checked the prefix size. ProcessHeader contains integers
        // only, including the name address which is never dereferenced.
        let header = unsafe { data.as_ptr().cast::<ProcessHeader>().read_unaligned() };
        let next = header.next as usize;
        let len = if next == 0 { data.len() } else { next };
        if len < size_of::<ProcessHeader>() || len > data.len() {
            return Err("系统返回的进程记录长度异常".into());
        }
        let (record, rest) = data.split_at(len);
        if header.pid != 0 {
            let pid = header.pid as u32;
            let name = process_name(record, &header).unwrap_or_else(|| format!("进程 {pid}"));
            result.push(Process {
                pid,
                name,
                working_set: header.working_set as u64,
                private_ws: header.private_ws,
                private_commit: header.private_commit as u64,
                peak_ws: header.peak_ws as u64,
                faults: header.faults,
                threads: header.threads,
                handles: header.handles,
                session: header.session,
                started: header.started,
            });
        }
        if next == 0 {
            break;
        }
        data = rest;
    }
    result.sort_unstable_by_key(|p| (std::cmp::Reverse(p.working_set), p.pid));
    Ok(result)
}

fn process_name(record: &[u8], header: &ProcessHeader) -> Option<String> {
    let len = usize::from(header.name_len);
    if len == 0 || !len.is_multiple_of(2) || header.name_len > header.name_capacity {
        return None;
    }
    let start = header.name_address.checked_sub(record.as_ptr() as usize)?;
    let name = record.get(start..start.checked_add(len)?)?;
    let units = name
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_le_bytes);
    Some(
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_sum_excludes_repurposed_and_modified() {
        let lists = PageLists {
            standby: [1, 2, 3, 4, 5, 6, 7, 8],
            free: 8,
            zeroed: 16,
            modified: 128,
            repurposed: [1024; 8],
            ..PageLists::default()
        };
        assert_eq!(lists.standby_total(), 36);
        assert_eq!(lists.available(), 60);
    }

    #[test]
    fn truncated_and_invalid_process_records_are_rejected() {
        assert!(parse_processes(&[0; 32]).is_err());
        let mut data = [0; size_of::<ProcessHeader>()];
        for next in [1, u32::MAX, data.len() as u32] {
            data[..4].copy_from_slice(&next.to_le_bytes());
            assert!(parse_processes(&data).is_err());
        }
    }

    #[test]
    fn localized_process_name_and_invalid_address() {
        let mut data = vec![0; size_of::<ProcessHeader>()];
        let label = "测试🦀.exe";
        data.extend(label.encode_utf16().flat_map(u16::to_le_bytes));
        let len = (data.len() - size_of::<ProcessHeader>()) as u16;
        let pid = offset_of!(ProcessHeader, pid);
        data[pid] = 42;
        let name = offset_of!(ProcessHeader, name_len);
        data[name..name + 2].copy_from_slice(&len.to_le_bytes());
        data[name + 2..name + 4].copy_from_slice(&len.to_le_bytes());
        let address = offset_of!(ProcessHeader, name_address);
        let valid = data.as_ptr() as usize + size_of::<ProcessHeader>();
        for pointer in [valid, 0, usize::MAX] {
            data[address..address + size_of::<usize>()].copy_from_slice(&pointer.to_le_bytes());
            let processes = parse_processes(&data).unwrap();
            assert_eq!(
                processes[0].name,
                if pointer == valid { label } else { "进程 42" }
            );
        }
    }

    #[test]
    fn live_windows_sample_includes_this_process() {
        let s = sample().unwrap();
        assert!(s.total > 0 && s.available <= s.total && s.page_size.is_power_of_two());
        assert!(s.commit_limit > 0);
        if let Some(ref lists) = s.lists {
            assert_eq!(s.available, lists.available());
        }
        let this = s
            .processes
            .iter()
            .find(|p| p.pid == std::process::id())
            .expect("missing self");
        assert!(this.name.to_ascii_lowercase().ends_with(".exe"));
        assert!(this.working_set > 0 && this.peak_ws >= this.working_set);
        assert!(this.private_ws > 0 && this.private_commit > 0);
        assert!(this.started > 0 && this.threads > 0);
    }
}
