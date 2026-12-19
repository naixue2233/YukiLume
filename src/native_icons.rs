//! Win32 icon ownership and off-thread, bounded process icon cache.
use super::*;
use image::{Frame, RgbaImage};
use std::{collections::HashMap, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME},
    Graphics::Gdi::*,
    Storage::FileSystem::GetDriveTypeW,
    System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    },
    UI::{
        Shell::ExtractIconExW,
        WindowsAndMessaging::{
            CreateIconFromResourceEx, DI_NORMAL, DestroyIcon, DrawIconEx, HICON,
        },
    },
};

pub struct OwnedIcon(pub HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}

pub fn percentage(total: u64, available: u64) -> Option<u8> {
    (total > 0).then(|| {
        ((total.saturating_sub(available) as u128 * 100 + total as u128 / 2) / total as u128) as u8
    })
}

// Rasterize either a dot grid or digits on a high-contrast tile. The height in an ICO DIB
// includes the bottom-up bitmap and a zeroed monochrome AND mask.
pub(super) fn meter_pixels(percent: u8, size: i32, dots: bool) -> Vec<u32> {
    const NUMBERS: [[u8; 5]; 10] = [
        [7, 5, 5, 5, 7],
        [2, 6, 2, 2, 7],
        [7, 1, 7, 4, 7],
        [7, 1, 7, 1, 7],
        [5, 5, 7, 1, 1],
        [7, 4, 7, 1, 7],
        [7, 4, 7, 5, 7],
        [7, 1, 1, 1, 1],
        [7, 5, 7, 5, 7],
        [7, 5, 7, 1, 7],
    ];
    let digits = percent.min(100).to_string();
    let n = size.clamp(16, 64) as usize;
    let mut dib = vec![0u32; 10 + n * n + n.div_ceil(32) * n];
    dib[..5].copy_from_slice(&[40, n as u32, n as u32 * 2, 0x00200001, 0]);
    if dots {
        // Four independent cells per row stay aligned at 100%, 125% and 150% DPI.
        let lit = (usize::from(percent.min(100)) * 16 + 50) / 100;
        let pitch = (n - 1) / 4;
        let gap = (n / 15).max(1);
        let side = pitch - gap;
        let inset = (n - (pitch * 4 - gap)) / 2;
        for y in 0..n {
            for x in 0..n {
                let radius = (n / 5) as f32;
                let dx = (radius - 0.5 - x.min(n - 1 - x) as f32).max(0.);
                let dy = (radius - 0.5 - y.min(n - 1 - y) as f32).max(0.);
                let dist = dx.hypot(dy);
                if dist > radius {
                    continue;
                }
                let mut color =
                    if dist > radius - 1. || x == 0 || y == 0 || x == n - 1 || y == n - 1 {
                        0xff47576b
                    } else {
                        0xff172130
                    };
                if x >= inset && y >= inset {
                    let (u, v) = (x - inset, y - inset);
                    if u / pitch < 4 && v / pitch < 4 && u % pitch < side && v % pitch < side {
                        let index = v / pitch * 4 + u / pitch;
                        let corner = |t: usize| t % pitch == 0 || t % pitch == side - 1;
                        if side < 4 || !corner(u) || !corner(v) {
                            color = if index >= lit {
                                0xff384b61
                            } else {
                                match percent {
                                    90.. => 0xffff827f,
                                    75.. => 0xffffbe62,
                                    _ => {
                                        [0xffecfaff, 0xff9fe8ff, 0xff55c6ff, 0xff42a6ff][v / pitch]
                                    }
                                }
                            };
                        }
                    }
                }
                dib[10 + y * n + x] = color;
            }
        }
        return dib;
    }
    let bg = match percent {
        90.. => 0xffb82932,
        75.. => 0xff965109,
        _ => 0xff2255b8,
    };
    let sx = (n / (digits.len() * 4)).max(1).min(n / 6);
    let sy = (n - 3) / 5;
    let left = (n - (digits.len() * 4 - 1) * sx) / 2;
    let top = (n - 5 * sy) / 2;
    dib[10..10 + n * n].fill(bg);
    for (k, b) in digits.bytes().enumerate() {
        for y in 0..sy * 5 {
            for x in 0..sx * 3 {
                if NUMBERS[(b - b'0') as usize][y / sy] & (4 >> (x / sx)) != 0 {
                    dib[10 + (n - 1 - top - y) * n + left + k * 4 * sx + x] = 0xffffffff;
                }
            }
        }
    }
    dib
}

pub fn meter(percent: u8, size: i32, dots: bool) -> Option<OwnedIcon> {
    let n = size.clamp(16, 64);
    let dib = meter_pixels(percent, size, dots);
    let icon = unsafe {
        CreateIconFromResourceEx(
            dib.as_ptr().cast(),
            (dib.len() * 4) as u32,
            1,
            0x30000,
            n as i32,
            n as i32,
            0,
        )
    };
    (!icon.is_null()).then(|| OwnedIcon(icon))
}

type Key = (u32, u64);
type Picture = Arc<RenderImage>;

pub(super) fn local_path((pid, started): Key) -> Option<Vec<u16>> {
    if pid == 0 || started == 0 {
        return None;
    }
    let mut path = vec![0u16; 32768];
    let mut n = path.len() as u32;
    let [mut birth, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    // Pair with the sampled creation time to avoid showing a reused PID's icon.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let valid = GetProcessTimes(h, &mut birth, &mut exit, &mut kernel, &mut user) != 0
            && (u64::from(birth.dwHighDateTime) << 32 | u64::from(birth.dwLowDateTime)) == started
            && QueryFullProcessImageNameW(h, 0, path.as_mut_ptr(), &mut n) != 0;
        CloseHandle(h);
        if !valid
            || n < 4
            || path[1] != 58
            || path[2] != 92
            || GetDriveTypeW([path[0], 58, 92, 0].as_ptr()) != 3
        {
            return None;
        }
    }
    path.truncate(n as usize);
    path.push(0);
    Some(path)
}

fn picture(path: &[u16]) -> Option<Picture> {
    const SIDE: i32 = 32;
    let mut icon = null_mut();
    // Only query the executable's icon resource. All handles stay on this worker.
    unsafe {
        if ExtractIconExW(path.as_ptr(), 0, &mut icon, null_mut(), 1) != 1 || icon.is_null() {
            return None;
        }
        let icon = OwnedIcon(icon);
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: SIDE,
                biHeight: -SIDE,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() {
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bmp);
        let mut result = None;
        if !old.is_null() && !bits.is_null() {
            let len = (SIDE * SIDE * 4) as usize;
            std::ptr::write_bytes(bits.cast::<u8>(), 0, len);
            if DrawIconEx(dc, 0, 0, icon.0, SIDE, SIDE, 0, null_mut(), DI_NORMAL) != 0 {
                GdiFlush();
                let mut data = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
                if data.chunks_exact(4).any(|px| px[3] > 0) {
                    for px in data.chunks_exact_mut(4) {
                        let a = px[3] as u32;
                        if a > 0 && a < 255 {
                            for c in &mut px[..3] {
                                *c = (*c as u32 * 255 / a).min(255) as u8;
                            }
                        }
                    }
                    result = RgbaImage::from_raw(SIDE as u32, SIDE as u32, data)
                        .map(|buf| Arc::new(RenderImage::new([Frame::new(buf)])));
                }
            }
            SelectObject(dc, old);
        }
        DeleteObject(bmp);
        DeleteDC(dc);
        result
    }
}

#[derive(Default)]
pub struct Icons {
    scanned: Option<u64>,
    entries: HashMap<Key, Option<Picture>>,
    pending: Option<Receiver<Vec<(Key, Option<Picture>)>>>,
}
impl Icons {
    pub fn get(&self, key: Key) -> Option<Picture> {
        self.entries.get(&key).cloned().flatten()
    }
    pub fn update(&mut self, sample: &core::Sample, w: &mut Window, cx: &mut Context<Atlas>) {
        if self.scanned == Some(sample.timestamp_ms) && self.pending.is_none() {
            return;
        }
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(images) => {
                    self.entries.extend(images);
                    cx.notify();
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(_) => {}
            }
            self.pending = None;
        }
        let mut candidates: Vec<_> = sample.processes.iter().collect();
        candidates.sort_unstable_by_key(|p| std::cmp::Reverse(p.working_set));
        let keys: std::collections::HashSet<_> = candidates
            .iter()
            .take(512)
            .map(|p| (p.pid, p.started))
            .collect();
        self.entries.retain(|key, value| {
            if keys.contains(key) {
                return true;
            }
            if let Some(image) = value {
                cx.drop_image(image.clone(), Some(w));
            }
            false
        });
        let todo: Vec<_> = candidates
            .iter()
            .take(512)
            .map(|p| (p.pid, p.started))
            .filter(|k| !self.entries.contains_key(k))
            .take(32)
            .collect();
        if todo.is_empty() {
            self.scanned = Some(sample.timestamp_ms);
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        cx.background_executor()
            .spawn(async move {
                let mut paths = HashMap::new();
                let results = todo
                    .into_iter()
                    .map(|key| {
                        let icon = local_path(key).and_then(|path| {
                            paths.entry(path).or_insert_with_key(|s| picture(s)).clone()
                        });
                        (key, icon)
                    })
                    .collect();
                let _ = tx.send(results);
            })
            .detach();
    }
}
#[cfg(test)]
mod tests {
    use super::{local_path, meter, percentage, picture};
    #[test]
    fn dot_grid_preserves_coverage_and_thresholds() {
        for n in [16usize, 20, 24, 32, 40, 48, 64] {
            let pixels = |v| super::meter_pixels(v, n as i32, true)[10..10 + n * n].to_vec();
            let empty = pixels(0);
            let changed = |v| pixels(v).iter().zip(&empty).filter(|(x, y)| x != y).count();
            assert_eq!(changed(50) * 2, changed(100));
            assert!(pixels(75).contains(&0xffffbe62));
            assert!(pixels(90).contains(&0xffff827f));
            assert_eq!(empty[0], 0);
        }
    }
    #[test]
    fn native_meter_handles_all_digit_widths() {
        assert_eq!(percentage(0, 0), None);
        assert_eq!(percentage(100, 120), Some(0));
        assert_eq!(percentage(u64::MAX, 0), Some(100));
        for v in [0, 7, 55, 89, 90, 100] {
            for n in [16, 20, 24, 32, 48] {
                assert!(meter(v, n, false).is_some());
                assert!(meter(v, n, true).is_some());
            }
        }
    }
    #[test]
    fn pid_reuse_does_not_resolve_wrong_executable() {
        let sample = crate::core::sample().unwrap();
        let p = sample
            .processes
            .iter()
            .find(|p| p.pid == std::process::id())
            .unwrap();
        assert!(local_path((p.pid, p.started.wrapping_add(1))).is_none());
    }
    #[test]
    fn reads_own_embedded_icon() {
        use std::os::windows::ffi::OsStrExt;
        let path: Vec<_> = std::env::current_exe()
            .unwrap()
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        assert!(picture(&path).is_some());
    }
}

pub fn file_action(key: Key, props: bool) -> Result<(), String> {
    let path = local_path(key).ok_or("进程已退出或无法访问本地程序文件")?;
    if props {
        use windows_sys::Win32::UI::Shell::{SHOP_FILEPATH, SHObjectProperties};
        if unsafe {
            SHObjectProperties(
                std::ptr::null_mut(),
                SHOP_FILEPATH as u32,
                path.as_ptr(),
                std::ptr::null(),
            )
        } == 0
        {
            return Err("无法打开文件属性".into());
        }
        Ok(())
    } else {
        let path = std::path::PathBuf::from(String::from_utf16_lossy(&path[..path.len() - 1]));
        crate::prefs::open_folder(path.parent().ok_or("找不到文件夹")?)
    }
}
