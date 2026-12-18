//! Symbol icons.
//!
//! Windows 11 ships Segoe Fluent Icons, while Windows 10 only has its
//! predecessor, Segoe MDL2 Assets. Most code points are shared, but the
//! clock icon used by the cleanup timer (`U+E917`) is Fluent-only; MDL2 has
//! the equivalent stopwatch at `U+E916`. Pick the installed family once so
//! the interface does not render empty boxes on Windows 10.

use std::sync::OnceLock;

const FLUENT: &str = "Segoe Fluent Icons";
const MDL2: &str = "Segoe MDL2 Assets";

static FAMILY: OnceLock<&'static str> = OnceLock::new();

pub(super) fn detect(cx: &gpui_kit::App) {
    let installed = cx.text_system().all_font_names();
    let family = if installed.iter().any(|name| name == FLUENT) {
        FLUENT
    } else {
        MDL2
    };
    let _ = FAMILY.set(family);
}

pub(super) fn family() -> &'static str {
    FAMILY.get().copied().unwrap_or(MDL2)
}

pub(super) fn clock() -> &'static str {
    if family() == FLUENT {
        "\u{e917}"
    } else {
        "\u{e916}"
    }
}
