#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;

use super::state::*;
use super::win_ffi::*;
use crate::i18n::tr;

unsafe fn get_or_create_font(st: &mut AppState, mono: bool, px: i32, weight: i32, italic: bool) -> HFONT {
    if st.fonts.dpi != st.dpi {
        st.fonts.clear();
        st.fonts.dpi = st.dpi;
    }
    let key = (mono, px, weight, italic);
    if let Some(&(_, cached)) = st.fonts.entries.iter().find(|&&(k, _)| k == key) {
        return cached;
    }
    let face = to_wide(if mono { "Consolas" } else { "Segoe UI" });
    let hf = CreateFontW(
        -st.s(px),
        0,
        0,
        0,
        weight,
        if italic { 1 } else { 0 },
        0,
        0,
        DEFAULT_CHARSET,
        0,
        0,
        CLEARTYPE_QUALITY,
        0,
        face.as_ptr(),
    );
    if !hf.is_null() {
        st.fonts.entries.push((key, hf));
    }
    hf
}

pub(super) unsafe fn make_font(st: &mut AppState, px: i32, weight: i32, italic: bool) -> HFONT {
    get_or_create_font(st, false, px, weight, italic)
}

pub(super) unsafe fn make_mono_font(st: &mut AppState, px: i32, weight: i32) -> HFONT {
    get_or_create_font(st, true, px, weight, false)
}

pub(super) unsafe fn text_width(hdc: HDC, font: HFONT, text: &str) -> i32 {
    ofd_core::gdi_shared::text_width(hdc, font, text)
}

pub(super) unsafe fn btn_width(hdc: HDC, font: HFONT, label: &str, min_px: i32, st: &AppState) -> i32 {
    (text_width(hdc, font, label) + st.s(28)).max(st.s(min_px))
}

pub(super) unsafe fn fill_rect(hdc: HDC, r: RECT, color: u32) {
    if r.right <= r.left || r.bottom <= r.top {
        return;
    }
    ofd_core::gdi_shared::fill_rect_opaque(hdc, r, color);
}

pub(super) unsafe fn draw_square_border(hdc: HDC, r: RECT, border: u32) {
    fill_rect(hdc, RECT { left: r.left, top: r.top, right: r.right, bottom: r.top + 1 }, border);
    fill_rect(hdc, RECT { left: r.left, top: r.bottom - 1, right: r.right, bottom: r.bottom }, border);
    fill_rect(hdc, RECT { left: r.left, top: r.top, right: r.left + 1, bottom: r.bottom }, border);
    fill_rect(hdc, RECT { left: r.right - 1, top: r.top, right: r.right, bottom: r.bottom }, border);
}

pub(super) unsafe fn draw_square_box(hdc: HDC, r: RECT, fill: u32, border: u32) {
    fill_rect(hdc, r, fill);
    draw_square_border(hdc, r, border);
}

pub(super) unsafe fn draw_text(hdc: HDC, text: &str, r: RECT, font: HFONT, color: u32, flags: u32) {
    ofd_core::gdi_shared::draw_text_w(hdc, text, r, font, color, flags | DT_NOPREFIX);
}

pub(super) fn hash2_u32(x: i32, y: i32) -> f64 {
    let mut n = (x.wrapping_mul(374_761_393)) ^ (y.wrapping_mul(668_265_263));
    n = (n ^ ((n as u32 >> 13) as i32)).wrapping_mul(1_274_126_177);
    let u = (n as u32) ^ ((n as u32) >> 16);
    (u as f64) / 4_294_967_295.0
}

pub(super) fn clamp_u8(v: f64) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

// Horizontally mirrored 5x7 pixel katakana + numerals (Simon Whiteley Matrix 1999 style, zero font dependency).
pub(super) const KATA_5X7: [[u8; 7]; 16] = ofd_core::gdi_shared::KATA_5X7_16;

pub(super) fn bold_glyph_rows(ch: char) -> Option<&'static [&'static str; 7]> {
    match ch {
        'Э' => Some(&["01110", "11011", "00011", "01111", "00011", "11011", "01110"]),
        'Т' => Some(&["1111", "1111", "0110", "0110", "0110", "0110", "0110"]),
        'А' => Some(&["01110", "11011", "11011", "11111", "11111", "11011", "11011"]),
        'П' => Some(&["11111", "11011", "11011", "11011", "11011", "11011", "11011"]),
        'К' => Some(&["11011", "11011", "11110", "11100", "11110", "11011", "11011"]),
        'О' => Some(&["01110", "11011", "11011", "11011", "11011", "11011", "01110"]),
        'М' => Some(&["1100011", "1110111", "1111111", "1101011", "1100011", "1100011", "1100011"]),
        'Н' => Some(&["11011", "11011", "11111", "11111", "11011", "11011", "11011"]),
        'Е' => Some(&["1111", "1100", "1110", "1110", "1100", "1100", "1111"]),
        'Ы' => Some(&["110011", "110011", "111011", "110111", "110111", "110111", "111011"]),
        'У' => Some(&["11011", "11011", "11011", "01111", "00011", "11011", "01110"]),
        'С' => Some(&["01111", "11011", "11000", "11000", "11000", "11011", "01111"]),
        'В' => Some(&["11110", "11011", "11110", "11110", "11011", "11011", "11110"]),
        'Г' => Some(&["11111", "11111", "11000", "11000", "11000", "11000", "11000"]),
        'Д' => Some(&["011110", "010010", "010010", "010010", "010010", "111111", "110011"]),
        'Л' => Some(&["00111", "01111", "11011", "11011", "11011", "11011", "11011"]),
        'И' => Some(&["110011", "110011", "110111", "111111", "111011", "110011", "110011"]),
        'Б' => Some(&["11111", "11000", "11110", "11011", "11011", "11011", "11110"]),
        'Р' => Some(&["11110", "11011", "11011", "11110", "11000", "11000", "11000"]),
        'Ш' => Some(&["1101011", "1101011", "1101011", "1101011", "1101011", "1101011", "1111111"]),
        'A' => Some(&["0110", "1001", "1001", "1111", "1001", "1001", "1001"]),
        'C' => Some(&["0111", "1100", "1000", "1000", "1000", "1100", "0111"]),
        'E' => Some(&["1111", "1100", "1110", "1110", "1100", "1100", "1111"]),
        'G' => Some(&["0111", "1100", "1000", "1011", "1001", "1101", "0111"]),
        'I' => Some(&["111", "010", "010", "010", "010", "010", "111"]),
        'K' => Some(&["1001", "1010", "1100", "1100", "1110", "1010", "1001"]),
        'L' => Some(&["1100", "1100", "1100", "1100", "1100", "1100", "1111"]),
        'M' => Some(&["10001", "11011", "11111", "10101", "10001", "10001", "10001"]),
        'N' => Some(&["1001", "1101", "1111", "1011", "1001", "1001", "1001"]),
        'O' => Some(&["0110", "1001", "1001", "1001", "1001", "1001", "0110"]),
        'P' => Some(&["1110", "1001", "1001", "1110", "1000", "1000", "1000"]),
        'R' => Some(&["1110", "1001", "1001", "1110", "1010", "1001", "1001"]),
        'S' => Some(&["0111", "1000", "1000", "0110", "0001", "0001", "1110"]),
        'T' => Some(&["1111", "0110", "0110", "0110", "0110", "0110", "0110"]),
        'U' => Some(&["1001", "1001", "1001", "1001", "1001", "1001", "0110"]),
        _ => None,
    }
}

pub(super) struct BoldWordGrid {
    pub(super) w: usize,
    pub(super) rows: [Vec<bool>; 7],
}

pub(super) fn rasterize_bold_word(word: &str) -> BoldWordGrid {
    let mut rows: [Vec<bool>; 7] = std::array::from_fn(|_| Vec::new());
    for (idx, ch) in word.chars().enumerate() {
        let Some(g) = bold_glyph_rows(ch) else {
            continue;
        };
        if idx > 0 {
            for r in 0..7 {
                rows[r].push(false);
            }
        }
        for r in 0..7 {
            for b in g[r].bytes() {
                rows[r].push(b == b'1');
            }
        }
    }
    let w = rows[0].len();
    BoldWordGrid { w, rows }
}

pub(super) const MAX_STAGE_WORD_COLS: usize = 60;

pub(super) fn stage_word_by_idx(idx: u8) -> &'static str {
    match idx {
        0 => tr("КОМПОНЕНТЫ", "COMPONENTS"),
        1 => tr("УСТАНОВКА", "INSTALLING"),
        2 => tr("ГОТОВО", "COMPLETE"),
        3 => tr("ПОДГОТОВКА", "PREPARING"),
        5 => tr("ОШИБКА", "ERROR"),
        6 => tr("РАСПАКОВКА", "UNPACKING"),
        _ => tr("УДАЛЕНИЕ", "UNINSTALL"),
    }
}

pub(super) fn screen_to_word_idx(screen: Screen, has_error: bool) -> u8 {
    match screen {
        Screen::Components => 0,
        Screen::Installing => 1,
        Screen::Done => if has_error { 5 } else { 2 },
        Screen::UninstallConfirm => 3,
        Screen::Uninstalling => 4,
        Screen::UninstallDone => if has_error { 5 } else { 2 },
    }
}

pub(super) fn screen_phase_mode(idx: u8) -> u8 {
    match idx {
        0 | 3 => 0,     // Comp / Prepare
        1 | 4 | 6 => 1, // Installing / Uninstalling / Unpacking (green thermal fill)
        5 => 3,         // Error
        _ => 2,         // Done
    }
}


pub(super) fn col_argb(a: u8, c: u32) -> u32 {
    let r = c & 0xFF;
    let g = (c >> 8) & 0xFF;
    let b = (c >> 16) & 0xFF;
    ((a as u32) << 24) | (r << 16) | (g << 8) | b
}

/// Variant 01 · Classic NVIDIA Green #76B900 circular GitHub Octocat icon left of Minimize.
pub(super) unsafe fn draw_github_icon(hdc: HDC, st: &AppState, rc: RECT, hovered: bool, bg_col: u32) {
    let mut gfx: *mut c_void = std::ptr::null_mut();
    if GdipCreateFromHDC(hdc, &mut gfx) != 0 || gfx.is_null() {
        return;
    }
    let _ = GdipSetSmoothingMode(gfx, 4 /* AntiAlias */);

    let cx = ((rc.left + rc.right) as f32) * 0.5;
    let cy = ((rc.top + rc.bottom) as f32) * 0.5;
    let r = (st.s(9) as f32).max(7.0);
    let fg = if hovered { rgb(138, 224, 16) } else { COL_GREEN };

    let mut br_fg: *mut c_void = std::ptr::null_mut();
    let mut br_cut: *mut c_void = std::ptr::null_mut();
    let mut pen_tail: *mut c_void = std::ptr::null_mut();
    let _ = GdipCreateSolidFill(col_argb(255, fg), &mut br_fg);
    let _ = GdipCreateSolidFill(col_argb(255, bg_col), &mut br_cut);
    let _ = GdipCreatePen1(col_argb(255, bg_col), (r * 0.14).max(1.2), 2, &mut pen_tail);

    if !br_fg.is_null() && !br_cut.is_null() {
        let _ = GdipFillEllipse(gfx, br_fg, cx - r, cy - r, r * 2.0, r * 2.0);

        // Octocat head dome
        let _ = GdipFillEllipse(gfx, br_cut, cx - r * 0.50, cy - r * 0.45, r * 1.0, r * 0.78);
        // Pointed cat ears
        let ear_l = [
            POINTF { x: cx - r * 0.44, y: cy - r * 0.22 },
            POINTF { x: cx - r * 0.40, y: cy - r * 0.62 },
            POINTF { x: cx - r * 0.14, y: cy - r * 0.36 },
        ];
        let ear_r = [
            POINTF { x: cx + r * 0.44, y: cy - r * 0.22 },
            POINTF { x: cx + r * 0.40, y: cy - r * 0.62 },
            POINTF { x: cx + r * 0.14, y: cy - r * 0.36 },
        ];
        let _ = GdipFillPolygon(gfx, br_cut, ear_l.as_ptr(), 3, 0);
        let _ = GdipFillPolygon(gfx, br_cut, ear_r.as_ptr(), 3, 0);

        // Octocat torso & tentacles meeting bottom arc
        let torso = [
            POINTF { x: cx - r * 0.28, y: cy + r * 0.26 },
            POINTF { x: cx + r * 0.28, y: cy + r * 0.26 },
            POINTF { x: cx + r * 0.32, y: cy + r * 0.96 },
            POINTF { x: cx - r * 0.32, y: cy + r * 0.96 },
        ];
        let _ = GdipFillPolygon(gfx, br_cut, torso.as_ptr(), 4, 0);

        // Curly Octocat tail curving up from bottom-left
        if !pen_tail.is_null() {
            let _ = GdipSetPenStartCap(pen_tail, 2);
            let _ = GdipSetPenEndCap(pen_tail, 2);
            let _ = GdipDrawBezier(
                gfx, pen_tail,
                cx - r * 0.24, cy + r * 0.68,
                cx - r * 0.56, cy + r * 0.68,
                cx - r * 0.52, cy + r * 0.30,
                cx - r * 0.72, cy + r * 0.24,
            );
        }
    }

    if !pen_tail.is_null() { let _ = GdipDeletePen(pen_tail); }
    if !br_cut.is_null() { let _ = GdipDeleteBrush(br_cut); }
    if !br_fg.is_null() { let _ = GdipDeleteBrush(br_fg); }
    let _ = GdipDeleteGraphics(gfx);
}


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RowTone {
    Normal,
    CleanSafe,
    DangerUnchecked,
}

pub(super) fn checkbox_row_colors(
    hovered: bool,
    checked: bool,
    locked: bool,
    tone: RowTone,
) -> (u32, u32, u32, u32, u32) {
    let card_border = match tone {
        RowTone::CleanSafe if checked => if hovered { COL_GREEN } else { COL_GREEN_DARK },
        RowTone::DangerUnchecked if !checked => if hovered { rgb(232, 74, 78) } else { COL_RED_HOVER },
        _ => if hovered { COL_GREEN_DARK } else { COL_BORDER },
    };
    let box_fill = if checked {
        if locked { COL_GREEN_DARK } else { COL_GREEN }
    } else {
        COL_BG
    };
    let box_border = if checked {
        box_fill
    } else if tone == RowTone::DangerUnchecked {
        COL_RED_HOVER
    } else if locked {
        COL_BORDER
    } else {
        COL_MUTED
    };
    let title_col = if locked && !checked {
        COL_MUTED
    } else if tone == RowTone::DangerUnchecked && !checked {
        rgb(245, 118, 122)
    } else {
        COL_TEXT
    };
    let sub_col = if tone == RowTone::DangerUnchecked && !checked {
        rgb(218, 150, 154)
    } else {
        COL_MUTED
    };
    (card_border, box_fill, box_border, title_col, sub_col)
}

pub(super) unsafe fn draw_checkbox_row(
    hdc: HDC,
    st: &mut AppState,
    rect: RECT,
    id: HitId,
    checked: bool,
    locked: bool,
    tone: RowTone,
    title: &str,
    sub: &str,
    f_title: HFONT,
    f_sub: HFONT,
) {
    let hovered = !locked && st.hover == id;
    let fill = if hovered { COL_CARD_HOVER } else { COL_CARD };
    let (border, box_fill, box_border, title_col, sub_col) = checkbox_row_colors(hovered, checked, locked, tone);
    draw_square_box(hdc, rect, fill, border);

    let bs = st.s(18);
    let bx = rect.left + st.s(14);
    let by = rect.top + (rect.h() - bs) / 2;
    let box_rc = RECT { left: bx, top: by, right: bx + bs, bottom: by + bs };
    draw_square_box(hdc, box_rc, box_fill, box_border);

    if checked {
        let pen = CreatePen(PS_SOLID, st.s(2).max(2), COL_DARK_TXT);
        let op = SelectObject(hdc, pen as HGDIOBJ);
        MoveToEx(hdc, bx + st.s(4), by + st.s(9), std::ptr::null_mut());
        LineTo(hdc, bx + st.s(8), by + st.s(13));
        LineTo(hdc, bx + st.s(14), by + st.s(5));
        SelectObject(hdc, op);
        DeleteObject(pen as HGDIOBJ);
    }

    let tx = bx + bs + st.s(14);
    draw_text(
        hdc,
        title,
        RECT { left: tx, top: rect.top + st.s(6), right: rect.right - st.s(12), bottom: rect.top + st.s(24) },
        f_title,
        title_col,
        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
    );
    draw_text(
        hdc,
        sub,
        RECT { left: tx, top: rect.top + st.s(24), right: rect.right - st.s(12), bottom: rect.bottom - st.s(5) },
        f_sub,
        sub_col,
        DT_LEFT | DT_SINGLELINE | DT_END_ELLIPSIS,
    );

    if !locked {
        st.hits.push(HitRect { id, rect });
    }
}

pub(super) unsafe fn draw_button(hdc: HDC, st: &mut AppState, rect: RECT, id: HitId, label: &str, primary: bool, danger: bool, f_btn: HFONT) {
    let hovered = st.hover == id;
    let (fill, border, txt_col) = if danger {
        (if hovered { COL_RED_HOVER } else { COL_RED }, COL_RED, COL_TEXT)
    } else if primary {
        (if hovered { COL_GREEN_HOVER } else { COL_GREEN }, COL_GREEN, COL_DARK_TXT)
    } else {
        (if hovered { COL_CARD_HOVER } else { COL_CARD }, COL_BORDER, COL_TEXT)
    };
    draw_square_box(hdc, rect, fill, border);
    draw_text(hdc, label, rect, f_btn, txt_col, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    st.hits.push(HitRect { id, rect });
}

