use std::{env, fs, path::PathBuf};

// A multiresolution, uncompressed ICO. The same artwork is used for the
// executable, the native window, the notification-area icon and the header.
// Common DPI scales are included so the tray and title-bar icons stay sharp.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128];
    let mut ico = vec![0, 0, 1, 0];
    ico.extend((sizes.len() as u16).to_le_bytes());
    let mut images = Vec::new();
    for n in sizes {
        let mut img = Vec::new();
        for x in [40u32, n, n * 2, 0x00200001, 0, n * n * 4, 0, 0, 0, 0] {
            img.extend(x.to_le_bytes());
        }
        let mut rgba = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let mut sums = [0u32; 4];
                for i in 0..4 {
                    for j in 0..4 {
                        let u = (x as f32 + (i as f32 + 0.5) / 4.) / n as f32;
                        let v = (y as f32 + (j as f32 + 0.5) / 4.) / n as f32;
                        let dist = (((u - 0.5).abs() - 0.28).max(0.).powi(2)
                            + ((v - 0.5).abs() - 0.28).max(0.).powi(2))
                        .sqrt();
                        if dist > 0.215 {
                            continue;
                        }
                        let mut c = [30u32, 60, 152];
                        c[0] += (u * 20.) as u32;
                        c[1] += ((1. - v) * 40.) as u32;
                        c[2] += ((1. - v) * 78.) as u32;
                        for (h, col) in [
                            (0.68, [90, 220, 231]),
                            (0.50, [170, 215, 255]),
                            (0.32, [255, 255, 255]),
                        ] {
                            let d = (u - 0.5).abs();
                            if d < 0.328 && (v - h).abs() < 0.155 - d * 0.47 {
                                c = col;
                            }
                        }
                        for k in 0..3 {
                            sums[k] += c[k]
                        }
                        sums[3] += 1;
                    }
                }
                for k in 0..3 {
                    rgba.push((sums[k] / sums[3].max(1)) as u8);
                }
                rgba.push((255 * sums[3] / 16) as u8);
            }
        }
        for row in rgba.chunks(4 * n as usize).rev() {
            for px in row.chunks(4) {
                img.extend([px[2], px[1], px[0], px[3]])
            }
        }
        img.resize(img.len() + (n * n.div_ceil(32) * 4) as usize, 0);
        ico.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((img.len() as u32).to_le_bytes());
        ico.extend((6 + 16 * sizes.len() as u32 + images.len() as u32).to_le_bytes());
        images.extend(img);
    }
    ico.extend(images);
    let path = dir.join("atlas.ico");
    fs::write(&path, ico).unwrap();
    winresource::WindowsResource::new()
        .set_icon(path.to_str().unwrap())
        .set("ProductName", "RAM Atlas")
        .set("FileDescription", "RAM Atlas · 内存分析器")
        .compile()
        .unwrap();
}
