//! Color-only exchange. Keep private settings and recent picks out of shared files.
use super::*;
use crate::{
    prefs::{AccentMode, ThemePref},
    shell::{Palette, column, row, text},
};
use std::{io::Read, path::Path};

const LIMIT: usize = 8;
pub fn normalize(colors: &mut Vec<String>) {
    let mut out = vec![];
    for s in colors.iter().filter_map(|s| accent::normalize_hex(s)) {
        if !out.contains(&s) {
            out.push(s)
        }
        if out.len() == LIMIT {
            break;
        }
    }
    *colors = out;
}
pub fn remember(colors: &mut Vec<String>, value: &str) {
    colors.retain(|s| s != value);
    colors.insert(0, value.into());
    colors.truncate(LIMIT);
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaletteFile {
    palette_version: u32,
    theme: ThemePref,
    color: String,
    favorites: Vec<String>,
}
impl PaletteFile {
    pub fn from_prefs(p: &Prefs) -> Self {
        Self {
            palette_version: 1,
            theme: p.theme,
            color: p.accent_color.clone(),
            favorites: p.favorites.clone(),
        }
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        snapshot::atomic_write(path, |out| out.write_all(&json))
            .map_err(|e| format!("配色导出失败，{e}"))
    }
    pub fn read(path: &Path) -> Result<Self, String> {
        let mut buf = vec![];
        std::fs::File::open(path)
            .and_then(|f| f.take(16385).read_to_end(&mut buf))
            .map_err(|e| format!("读取配色失败，{e}"))?;
        if buf.len() > 16384 {
            return Err("配色文件超过 16 KiB".into());
        }
        let mut file: Self = serde_json::from_slice(&buf)
            .map_err(|_| "请选择 RAM Atlas 导出的配色 JSON".to_owned())?;
        if file.palette_version != 1
            || file.favorites.len() > LIMIT
            || file
                .favorites
                .iter()
                .any(|v| accent::parse_hex(v).is_none())
        {
            return Err("配色文件版本、收藏数量或颜色无效".into());
        }
        file.color = accent::normalize_hex(&file.color).ok_or("主题颜色无效")?;
        normalize(&mut file.favorites);
        Ok(file)
    }
}

impl Atlas {
    pub(super) fn toggle_favorite(&mut self, cx: &mut Context<Self>) {
        let value = &self.prefs.accent_color;
        let list = &mut self.prefs.favorites;
        if let Some(i) = list.iter().position(|s| s == value) {
            list.remove(i);
        } else if list.len() < LIMIT {
            list.push(value.clone());
        } else {
            self.note("已收藏 8 种颜色，请先取消一个收藏");
            return;
        }
        self.save_prefs(cx);
    }

    pub(super) fn apply_palette(
        &mut self,
        file: PaletteFile,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut p = self.prefs.clone();
        p.theme = file.theme;
        p.accent_mode = AccentMode::Custom;
        p.accent_color = file.color;
        // Preserve personal favorites; an import never silently evicts one.
        let mut omitted = false;
        for value in file.favorites {
            if !p.favorites.contains(&value) {
                if p.favorites.len() == LIMIT {
                    omitted = true;
                    break;
                }
                p.favorites.push(value);
            }
        }
        remember(&mut p.recent_colors, &p.accent_color);
        if !self.headless
            && let Err(err) = prefs::save(&p)
        {
            self.note(format!("配色导入未生效，{err}"));
            return;
        }
        self.cancel_pick(w, cx);
        self.prefs = p;
        self.accent_error = None;
        self.settings_error = None;
        self.sync_accent_input(w, cx);
        self.dark = self.resolved_dark(w.appearance());
        accent::set_base(self.prefs.accent_base());
        shell::theme(self.dark, prefs::resolve_font(&self.prefs, &self.fonts), cx);
        self.note(if omitted {
            "已应用配色，收藏已满，部分颜色未加入"
        } else {
            "已应用配色并合并收藏"
        });
        cx.notify();
    }

    pub(super) fn palette_library(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let saved = self.prefs.favorites.contains(&self.prefs.accent_color);
        let actions = row()
            .flex_wrap()
            .gap(px(4.))
            .child(
                self.btn(
                    "star-color",
                    Cmd::Favorite,
                    if saved { "\u{e735}" } else { "\u{e734}" },
                    if saved {
                        "取消收藏"
                    } else {
                        "收藏颜色"
                    },
                    "最多收藏 8 种颜色",
                    cx,
                )
                .text_color(p.accent),
            )
            .child(self.btn(
                "import-color",
                Cmd::ImportPalette,
                "\u{e8b5}",
                "导入配色",
                "应用主题与颜色，合并收藏",
                cx,
            ))
            .child(self.btn(
                "export-color",
                Cmd::ExportPalette,
                "\u{e898}",
                "导出配色",
                "导出主题、当前颜色和收藏",
                cx,
            ));
        let mut panel = column().w_full().gap(px(8.)).child(actions);
        for (section, title, values) in [
            (100, "我的收藏", &self.prefs.favorites),
            (200, "最近使用", &self.prefs.recent_colors),
        ] {
            if values.is_empty() {
                continue;
            }
            let mut chips = row().flex_wrap().gap(px(6.));
            for (i, value) in values.iter().enumerate() {
                if let Some(rgb) = accent::parse_hex(value) {
                    chips = chips.child(self.accent_swatch(
                        p,
                        section + i,
                        rgb,
                        self.picker.value() == rgb,
                        cx,
                    ));
                }
            }
            panel = panel.child(
                row()
                    .gap(px(12.))
                    .child(text(title, 12., p.muted).flex_none())
                    .child(chips),
            );
        }
        panel
    }
}

#[cfg(test)]
mod tests {
    use super::{PaletteFile, Prefs, normalize, remember};
    #[test]
    fn recent_is_bounded_and_normalized() {
        let mut colors = vec!["#fff".into(), "FFFFFF".into(), "wrong".into()];
        normalize(&mut colors);
        assert_eq!(colors, ["#FFFFFF"]);
        for i in 1..10 {
            remember(&mut colors, &format!("#00000{i}"))
        }
        remember(&mut colors, "#000005");
        assert_eq!(colors.len(), 8);
        assert_eq!(colors[0], "#000005");
    }
    #[test]
    fn palettes_roundtrip_without_private_settings_and_reject_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.json");
        let mut p = Prefs::default();
        p.favorites.push("#ABCDEF".into());
        PaletteFile::from_prefs(&p).save(&path).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(!json.contains("hotkey") && !json.contains("recent_colors"));
        assert_eq!(PaletteFile::read(&path).unwrap().favorites, p.favorites);
        for bad in [
            json.replace("ABCDEF", "xyz"),
            json.replace("version\": 1", "version\": 2"),
            " ".repeat(16385),
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(PaletteFile::read(&path).is_err());
        }
    }
}
