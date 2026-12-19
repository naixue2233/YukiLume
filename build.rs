use std::{env, fs, path::PathBuf};

// A multiresolution, uncompressed ICO. The same artwork is used for the
// executable, the native window, the notification-area icon and the header.
// Common DPI scales are included so the tray and title-bar icons stay sharp.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    println!("cargo:rerun-if-changed=assets/yuki.png");
    let art = image::open("assets/yuki.png").unwrap().into_rgba8();
    let sizes = [16u32, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut ico = vec![0, 0, 1, 0];
    ico.extend((sizes.len() as u16).to_le_bytes());
    let mut images = Vec::new();
    for n in sizes {
        let mut img = Vec::new();
        for x in [40u32, n, n * 2, 0x00200001, 0, n * n * 4, 0, 0, 0, 0] {
            img.extend(x.to_le_bytes());
        }
        let scaled = image::imageops::resize(&art, n, n, image::imageops::FilterType::Lanczos3);
        let rgba = scaled.as_raw();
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
        .set("ProductName", "YukiLume")
        .set("FileDescription", "YukiLume · 内存分析器")
        .compile()
        .unwrap();
}
