//! Lightweight EN/RU UI & diagnostics localization (auto-detected via GetUserDefaultUILanguage).

use std::sync::atomic::{AtomicBool, Ordering};

static LANG_IS_RU: AtomicBool = AtomicBool::new(true);

extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

/// Detect Russian UI language (primary LANG_RUSSIAN = 0x19) or apply explicit `--lang=en|ru`.
pub fn init_from_args(args: &[String]) {
    for a in args {
        if a.eq_ignore_ascii_case("--lang=en") || a.eq_ignore_ascii_case("/lang=en") {
            LANG_IS_RU.store(false, Ordering::Relaxed);
            return;
        }
        if a.eq_ignore_ascii_case("--lang=ru") || a.eq_ignore_ascii_case("/lang=ru") {
            LANG_IS_RU.store(true, Ordering::Relaxed);
            return;
        }
    }
    let lcid = unsafe { GetUserDefaultUILanguage() };
    let primary = lcid & 0x03FF;
    LANG_IS_RU.store(primary == 0x19, Ordering::Relaxed);
}

#[inline]
pub fn is_ru() -> bool {
    LANG_IS_RU.load(Ordering::Relaxed)
}

#[inline]
pub fn tr(ru: &'static str, en: &'static str) -> &'static str {
    if is_ru() { ru } else { en }
}
