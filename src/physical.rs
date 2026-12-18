//! x64 Windows physical RAM metadata. No driver, no reads of page contents.
//! The private NT layouts are documented in System Informer's phnt headers
//! (ntpfapi.h and ntmmapi.h). Do not persist the raw identity records.

use serde::{Deserialize, Serialize};
use std::{
    ffi::c_void,
    marker::PhantomData,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, ERROR_NO_TOKEN, ERROR_SUCCESS, GetLastError, LUID},
        Security::{
            AdjustTokenPrivileges, ImpersonateSelf, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW,
            RevertToSelf, SE_PRIVILEGE_ENABLED, SE_PROF_SINGLE_PROCESS_NAME, SecurityImpersonation,
            TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
        },
        System::{
            Registry::{HKEY_LOCAL_MACHINE, REG_RESOURCE_LIST, RRF_RT_ANY, RegGetValueW},
            Threading::{GetCurrentThread, OpenThreadToken},
        },
    },
    core::w,
};

pub const USES: [&str; 16] = [
    "进程私有",
    "映射文件",
    "共享内存",
    "页表",
    "分页池",
    "非分页池",
    "系统 PTE",
    "会话私有",
    "文件系统元数据",
    "AWE",
    "驱动锁定",
    "内核栈",
    "其他 (12)",
    "大页",
    "超大页",
    "未分配或未知",
];
// Code 5 in the PFN response need not match SystemMemoryListInformation's
// BadPageCount. Keep the raw list index and avoid diagnosing hardware faults.
pub const LISTS: [&str; 8] = [
    "已清零",
    "空闲",
    "备用",
    "已修改",
    "修改未写回",
    "其他 (5)",
    "活动",
    "过渡",
];
const PAGE_SIZE: u64 = 4096;
const MAX_RANGES: usize = 65_536;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Range {
    /// First physical byte address.
    pub start: u64,
    pub pages: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Physical {
    pub page_size: u64,
    pub ranges: Vec<Range>,
    /// counts[usage][list], denominated in pages.
    pub counts: [[u64; 8]; 16],
    /// One byte per page in physical range order. Empty if the scan failed.
    #[serde(skip)]
    pub pages: Vec<u8>,
    pub warning: Option<String>,
}

pub fn usage(code: u8) -> usize {
    (code & 15) as usize
}

pub fn list(code: u8) -> usize {
    ((code >> 4) & 7) as usize
}

impl Physical {
    pub fn address(&self, index: usize) -> Option<u64> {
        let mut offset = index as u64;
        for r in &self.ranges {
            if offset < r.pages {
                return r.start.checked_add(offset.checked_mul(self.page_size)?);
            }
            offset -= r.pages;
        }
        None
    }
}

pub(crate) fn valid_ranges(ranges: &[Range]) -> bool {
    let mut end = 0;
    !ranges.is_empty()
        && ranges.len() <= MAX_RANGES
        && ranges.iter().all(|r| {
            if r.start < end || !r.start.is_multiple_of(PAGE_SIZE) || r.pages == 0 {
                return false;
            }
            let Some(next) = r
                .pages
                .checked_mul(PAGE_SIZE)
                .and_then(|n| r.start.checked_add(n))
            else {
                return false;
            };
            end = next;
            true
        })
}

/// Enable only the worker thread's own profiling privilege while needed.
/// Never replace an existing impersonation context, or change the process token.
/// The marker prevents moving this guard to another thread for cleanup.
pub(crate) struct ThreadProfile(PhantomData<*const ()>);

impl ThreadProfile {
    pub(crate) fn enter() -> Option<Self> {
        let mut token = null_mut();
        let mut luid = LUID::default();
        // SAFETY: out parameters are live stack variables. The pseudo-handle is
        // not closed. Both possible real token handles are closed before return.
        unsafe {
            let thread = GetCurrentThread();
            if OpenThreadToken(thread, TOKEN_QUERY, 1, &mut token) != 0 {
                CloseHandle(token);
                return None;
            }
            if GetLastError() != ERROR_NO_TOKEN
                || LookupPrivilegeValueW(null(), SE_PROF_SINGLE_PROCESS_NAME, &mut luid) == 0
                || ImpersonateSelf(SecurityImpersonation) == 0
            {
                return None;
            }
            let guard = Self(PhantomData);
            if OpenThreadToken(thread, TOKEN_ADJUST_PRIVILEGES, 1, &mut token) == 0 {
                return None;
            }
            let request = TOKEN_PRIVILEGES {
                PrivilegeCount: 1,
                Privileges: [LUID_AND_ATTRIBUTES {
                    Luid: luid,
                    Attributes: SE_PRIVILEGE_ENABLED,
                }],
            };
            let enabled = AdjustTokenPrivileges(token, 0, &request, 0, null_mut(), null_mut()) != 0
                && GetLastError() == ERROR_SUCCESS;
            CloseHandle(token);
            enabled.then_some(guard)
        }
    }
}

impl Drop for ThreadProfile {
    fn drop(&mut self) {
        // SAFETY: the guard is only constructed after ImpersonateSelf.
        unsafe { RevertToSelf() };
    }
}

#[repr(C)]
struct Query {
    version: u32,
    signature: u32,
    class: u32,
    payload: *mut c_void,
    bytes: u32,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(
        class: u32,
        info: *mut c_void,
        length: u32,
        required: *mut u32,
    ) -> i32;
}

fn query(class: u32, payload: &mut [u64]) -> (u32, u32) {
    let mut request = Query {
        version: 45,
        signature: 0x6b75_6843,
        class,
        payload: payload.as_mut_ptr().cast(),
        bytes: size_of_val(payload) as u32,
    };
    let mut required = 0;
    // SAFETY: the envelope is the x64 SYSTEM_SUPERFETCH_INFORMATION layout,
    // the caller supplies bounded, 8-byte-aligned, exclusively owned storage.
    let status = unsafe {
        NtQuerySystemInformation(
            79,
            (&raw mut request).cast(),
            size_of::<Query>() as u32,
            &mut required,
        )
    };
    (status as u32, required)
}

fn native_ranges() -> Result<Vec<Range>, String> {
    // PF_PHYSICAL_MEMORY_RANGE_INFO_V2 has a 16-byte header and 16-byte records.
    let mut raw = vec![0u64; 2 + 128 * 2];
    raw[0] = 2;
    let (mut status, needed) = query(17, &mut raw);
    if status == 0xC000_0023 && needed as usize <= (1 + MAX_RANGES) * 16 {
        raw.resize((needed as usize).div_ceil(8).max(2), 0);
        raw[0] = 2;
        status = query(17, &mut raw).0;
    }
    if status != 0 {
        return Err(format!("系统不支持物理范围查询（0x{status:08X}）"));
    }
    let count = raw[1] as u32 as usize;
    let invalid = "系统返回的物理范围无效";
    let mut ranges = Vec::new();
    for pair in raw.get(2..2 + count * 2).ok_or(invalid)?.as_chunks::<2>().0 {
        ranges.push(Range {
            start: pair[0].checked_mul(PAGE_SIZE).ok_or(invalid)?,
            pages: pair[1],
        });
    }
    if !valid_ranges(&ranges) {
        return Err(invalid.into());
    }
    Ok(ranges)
}

fn registry_ranges() -> Option<Vec<Range>> {
    let mut bytes = vec![0u8; 64 * 1024];
    let mut size = bytes.len() as u32;
    let mut kind = 0;
    // SAFETY: static NUL-terminated wide names, initialized buffer and size.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\RESOURCEMAP\\System Resources\\Physical Memory"),
            w!(".Translated"),
            RRF_RT_ANY,
            &mut kind,
            bytes.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != ERROR_SUCCESS || kind != REG_RESOURCE_LIST {
        return None;
    }
    parse_resources(bytes.get(..size as usize)?)
}

// x64 CM_RESOURCE_LIST. Each CM_PARTIAL_RESOURCE_DESCRIPTOR is packed at
// 4-byte alignment. Large memory lengths use 40-, 48- or 64-bit scaling.
fn parse_resources(mut data: &[u8]) -> Option<Vec<Range>> {
    let mut ranges = Vec::new();
    let (group_bytes, rest) = data.split_first_chunk::<4>()?;
    let groups = u32::from_le_bytes(*group_bytes);
    data = rest;
    for _ in 0..groups {
        let (header, rest) = data.split_first_chunk::<16>()?;
        data = rest;
        let count = u32::from_le_bytes(header[12..16].try_into().ok()?);
        for _ in 0..count {
            let (item, rest) = data.split_first_chunk::<20>()?;
            data = rest;
            let flags = u16::from_le_bytes([item[2], item[3]]);
            let shift = match (item[0], flags & 0x0e00) {
                (3, _) => 0,
                (7, 0x200) => 8,
                (7, 0x400) => 16,
                (7, 0x800) => 32,
                _ => return None,
            };
            let start = u64::from_le_bytes(item[4..12].try_into().ok()?);
            let len = (u32::from_le_bytes(item[12..16].try_into().ok()?) as u64) << shift;
            if !len.is_multiple_of(PAGE_SIZE) {
                return None;
            }
            ranges.push(Range {
                start,
                pages: len / PAGE_SIZE,
            });
        }
    }
    ranges.sort_unstable_by_key(|r| r.start);
    valid_ranges(&ranges).then_some(ranges)
}

fn page_code(identity: u64) -> u8 {
    // Only the two low bitfields are relevant. The rest may carry opaque OS
    // references that must not be retained. Zeroed/free pages and entries
    // with unknown state have no reliable usage field (often 0 = private).
    let code = (identity & 0x7f) as u8;
    match list(code) {
        0 | 1 | 5 => (code & 0x70) | 15,
        _ => code,
    }
}

fn scan(out: &mut Physical) -> Result<(), String> {
    // PF_PFN_PRIO_REQUEST is 192 bytes up to the array of 24-byte identities.
    const HEADER: usize = 192 / 8;
    const BATCH: usize = 32_768;
    let mut buf = vec![0u64; HEADER + 3 * BATCH];
    let total: u64 = out.ranges.iter().map(|r| r.pages).sum();
    if total > 256 * 1024 * 1024 {
        return Err("物理内存超过 1 TiB，已跳过逐页扫描".into());
    }
    let mut pages = Vec::new();
    pages
        .try_reserve_exact(total as usize)
        .map_err(|_| "没有足够的内存完成逐页扫描")?;
    let mut counts = [[0u64; 8]; 16];
    for range in &out.ranges {
        for offset in (0..range.pages).step_by(BATCH) {
            let first = range.start / PAGE_SIZE + offset;
            let n = ((range.pages - offset) as usize).min(BATCH);
            let raw = &mut buf[..HEADER + 3 * n];
            raw.fill(0);
            raw[0] = 1;
            raw[1] = n as u64;
            for (i, record) in raw[HEADER..].as_chunks_mut::<3>().0.iter_mut().enumerate() {
                record[1] = first + i as u64;
            }
            let (status, _) = query(6, raw);
            if status != 0 {
                return Err(format!("系统未提供物理页数据（0x{status:08X}）"));
            }
            for (i, record) in raw[HEADER..].as_chunks::<3>().0.iter().enumerate() {
                if record[1] != first + i as u64 {
                    return Err("系统返回的物理页序号不匹配".into());
                }
                let code = page_code(record[0]);
                counts[usage(code)][list(code)] += 1;
                pages.push(code);
            }
        }
    }
    out.counts = counts;
    out.pages = pages;
    Ok(())
}

pub fn capture() -> Result<Physical, String> {
    let guard = ThreadProfile::enter();
    let ranges = if guard.is_some() {
        native_ranges()
    } else {
        Err("物理页扫描需要以管理员身份运行".into())
    };
    let (ranges, warning) = match ranges {
        Ok(ranges) => (ranges, None),
        Err(message) => {
            let ranges = registry_ranges().ok_or_else(|| message.clone())?;
            (ranges, Some(message))
        }
    };
    let mut out = Physical {
        page_size: PAGE_SIZE,
        ranges,
        counts: [[0; 8]; 16],
        pages: vec![],
        warning,
    };
    if out.warning.is_none() {
        out.warning = scan(&mut out).err();
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_account_for_holes_and_overflow() {
        let mut p = Physical {
            page_size: PAGE_SIZE,
            ranges: vec![
                Range {
                    start: PAGE_SIZE,
                    pages: 2,
                },
                Range {
                    start: 5 * PAGE_SIZE,
                    pages: 2,
                },
            ],
            counts: [[0; 8]; 16],
            pages: vec![],
            warning: None,
        };
        assert!(valid_ranges(&p.ranges));
        assert_eq!(p.address(1), Some(2 * PAGE_SIZE));
        assert_eq!(p.address(2), Some(5 * PAGE_SIZE));
        assert_eq!(p.address(4), None);
        p.ranges[1].start = PAGE_SIZE;
        assert!(!valid_ranges(&p.ranges));
        p.ranges[1].start = u64::MAX;
        assert_eq!(p.address(3), None);
        p.ranges[0].pages = u64::MAX;
        assert_eq!(p.address(usize::MAX - 1), None);
        assert!(!valid_ranges(&p.ranges));
    }

    #[test]
    fn privacy_and_classification() {
        // High bits may vary without changing the page's reported classification.
        let code = page_code(0xffff_ffff_ffff_ffe1);
        assert_eq!(code, 0x61);
        assert_eq!(usage(code), 1);
        assert_eq!(list(code), 6);
        for state in [0, 1, 5] {
            let code = page_code(state << 4);
            assert_eq!(usage(code), 15);
            assert_eq!(list(code), state as usize);
        }
        for byte in 0..=255 {
            assert!(usage(byte) < USES.len() && list(byte) < LISTS.len());
        }
    }

    #[test]
    fn registry_ranges_decode_large_lengths_and_reject_truncation() {
        let mut data = [0u8; 60];
        data[0] = 1;
        data[16] = 2;
        data[20] = 3;
        data[24..32].copy_from_slice(&PAGE_SIZE.to_le_bytes());
        data[32..36].copy_from_slice(&(PAGE_SIZE as u32).to_le_bytes());
        data[40] = 7;
        data[43] = 2;
        data[44..52].copy_from_slice(&(1u64 << 32).to_le_bytes());
        data[52..56].copy_from_slice(&(1u32 << 25).to_le_bytes());
        let ranges = parse_resources(&data).unwrap();
        assert_eq!(ranges[0].pages, 1);
        assert_eq!(ranges[1].pages * PAGE_SIZE, 8 << 30);
        for i in 0..data.len() {
            assert!(parse_resources(&data[..i]).is_none());
        }
        data[43] = 0;
        assert!(parse_resources(&data).is_none());
    }

    #[test]
    #[ignore = "Live Windows x64 scan, requires profiling privilege"]
    fn live_capture() {
        let p = capture().unwrap();
        assert_eq!(p.warning, None);
        let total = p.ranges.iter().map(|r| r.pages).sum::<u64>();
        assert_eq!(p.counts.iter().flatten().sum::<u64>(), total);
        assert_eq!(p.pages.len() as u64, total);
        assert!(p.counts.iter().any(|row| row[6] > 0));
        let fallback = registry_ranges().unwrap();
        assert_eq!(fallback.iter().map(|r| r.pages).sum::<u64>(), total);
    }
}
