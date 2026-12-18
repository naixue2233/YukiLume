//! One system-wide action per explicit confirmation in the live UI.
//! No process-wide token changes, elevation, retries or scheduled actions.

use crate::physical::ThreadProfile;
use std::ffi::c_void;
use windows_sys::Win32::Foundation::{
    STATUS_ACCESS_DENIED, STATUS_INVALID_INFO_CLASS, STATUS_NOT_IMPLEMENTED, STATUS_NOT_SUPPORTED,
    STATUS_PRIVILEGE_NOT_HELD,
};

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtSetSystemInformation(class: u32, data: *const c_void, size: u32) -> i32;
}

const SYSTEM_MEMORY_LIST_INFORMATION: u32 = 80;

// Windows SYSTEM_MEMORY_LIST_COMMAND values, independent of menu order.
// https://ntdoc.m417z.com/system_memory_list_command
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Action {
    TrimWorkingSets = 2,
    FlushModified = 3,
    PurgeStandby = 4,
    PurgePriorityZero = 5,
}

pub const ALL: [Action; 4] = [
    Action::TrimWorkingSets,
    Action::FlushModified,
    Action::PurgeStandby,
    Action::PurgePriorityZero,
];

impl Action {
    pub const ALL: [Self; 4] = ALL;

    pub fn label(self) -> &'static str {
        match self {
            Self::TrimWorkingSets => "缩减进程工作集",
            Self::FlushModified => "写回已修改页面",
            Self::PurgeStandby => "清空全部备用列表",
            Self::PurgePriorityZero => "清空优先级 0 备用列表",
        }
    }

    pub fn warning(self) -> &'static str {
        match self {
            Self::TrimWorkingSets => {
                "Windows 将从各进程的工作集中移出可回收页面。应用再次访问这些页面时可能短暂卡顿。"
            }
            Self::FlushModified => {
                "Windows 将把已修改的页面写回磁盘。写入量可能较大，其他应用的读写速度可能暂时下降。"
            }
            Self::PurgeStandby => {
                "这会清空系统中所有优先级的备用缓存。备用页已计入可用内存，清空后再次打开应用或文件可能变慢。"
            }
            Self::PurgePriorityZero => {
                "这会清空系统中优先级最低的备用缓存。相关数据再次使用时可能需要从磁盘重新读取。"
            }
        }
    }

    /// Call on a worker thread only after confirmation. Success means
    /// Windows accepted the request, with no guarantee on reclaimed bytes.
    pub fn run(self) -> Result<(), String> {
        let _profile = ThreadProfile::enter().ok_or_else(|| {
            "当前权限不足，未执行操作。Windows 需要分析单个进程的权限。".to_owned()
        })?;
        let command = self as u32;
        // SAFETY: the OS receives a single valid 32-bit command by reference.
        // It remains live throughout this synchronous call.
        let status = unsafe {
            NtSetSystemInformation(
                SYSTEM_MEMORY_LIST_INFORMATION,
                (&raw const command).cast(),
                size_of::<u32>() as u32,
            )
        };
        check_status(status)
    }
}

fn check_status(status: i32) -> Result<(), String> {
    let reason = match status {
        0.. => return Ok(()),
        STATUS_ACCESS_DENIED | STATUS_PRIVILEGE_NOT_HELD => "当前权限不足，Windows 拒绝了操作",
        STATUS_INVALID_INFO_CLASS | STATUS_NOT_IMPLEMENTED | STATUS_NOT_SUPPORTED => {
            "当前 Windows 版本不支持此操作"
        }
        _ => "Windows 未能完成此操作",
    };
    Err(format!("{reason}（NTSTATUS 0x{status:08X}）"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Pure checks only. Do not invoke a system-wide action from a test.
    #[test]
    fn confirmation_options_are_distinct_and_match_nt_commands() {
        let expected = [
            (Action::TrimWorkingSets, 2),
            (Action::FlushModified, 3),
            (Action::PurgeStandby, 4),
            (Action::PurgePriorityZero, 5),
        ];
        for (action, code) in expected {
            assert!(Action::ALL.contains(&action));
            assert_eq!(action as u32, code);
            assert!(!action.label().is_empty());
            assert!(!action.warning().is_empty());
            for other in ALL {
                if other != action {
                    assert_ne!(action.label(), other.label());
                    assert_ne!(action.warning(), other.warning());
                }
            }
        }
    }

    #[test]
    fn distinguish_permission_and_unsupported_statuses() {
        assert_eq!(check_status(0), Ok(()));
        assert!(
            check_status(STATUS_PRIVILEGE_NOT_HELD)
                .unwrap_err()
                .contains("权限")
        );
        assert!(
            check_status(STATUS_ACCESS_DENIED)
                .unwrap_err()
                .contains("0xC0000022")
        );
        assert!(
            check_status(STATUS_NOT_SUPPORTED)
                .unwrap_err()
                .contains("不支持")
        );
        assert!(check_status(-1).unwrap_err().contains("0xFFFFFFFF"));
    }
}
