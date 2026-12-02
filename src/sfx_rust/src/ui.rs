//! Variant 03E Phosphor Console Win32 GDI interface for SFX unpacking.

use std::ffi::c_void;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;

use ofd_core::constants::SETUP_MUTEX;
use ofd_core::gdi_shared::{
    clamp_dpi_for_canvas, draw_close_x_glyph, draw_frame_rect, draw_text_w as draw_text,
    fill_rect_opaque as fill_rect, get_dpi_for_window, get_monitor_work_area,
    get_monitor_work_area_for_rect, text_width, BackBuffer, KATA_5X7_16,
};
use ofd_core::i18n::tr;
use ofd_core::win_types::*;

use super::extract::{cleanup_partial_unpack_dir, extract_archive, UiShared};
use super::sfx_meta::SfxMeta;
use super::{log_sfx_line, show_error_msg};

pub(super) use ofd_core::win_api::*;

extern "system" {
    fn AllowSetForegroundWindow(dwProcessId: u32) -> i32;
}

const WM_CREATE: u32 = 0x0001;
const WM_DESTROY: u32 = 0x0002;
const WM_PAINT: u32 = 0x000F;
const WM_CLOSE: u32 = 0x0010;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_SETTINGCHANGE: u32 = 0x001A;
const WM_SETCURSOR: u32 = 0x0020;
const WM_DISPLAYCHANGE: u32 = 0x007E;
const WM_NCHITTEST: u32 = 0x0084;
const WM_TIMER: u32 = 0x0113;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_DPICHANGED: u32 = 0x02E0;
const WM_APP_DONE: u32 = 0x8001;

const HTCAPTION: isize = 2;
const HTCLIENT: isize = 1;
const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_APPWINDOW: u32 = 0x0004_0000;
const SW_SHOW: i32 = 5;
const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;
const IDC_HAND: usize = 32649;
const IDC_ARROW: usize = 32512;
pub(super) const TRANSPARENT: i32 = 1;
const DT_LEFT: u32 = 0x0000_0000;
const DT_VCENTER: u32 = 0x0000_0004;
const DT_SINGLELINE: u32 = 0x0000_0020;
const DT_NOPREFIX: u32 = 0x0000_0800;
const DT_PATH_ELLIPSIS: u32 = 0x0000_4000;
const FW_NORMAL: i32 = 400;
const FW_BOLD: i32 = 700;
const TIMER_UI: usize = 1;

const COL_BG: u32 = rgb(14, 22, 16); // #0E1610 (03E Phosphor Console)
const COL_SCANLINE: u32 = rgb(22, 34, 21); // subtle CRT scanlines
const COL_BORDER: u32 = rgb(54, 70, 56); // #364638
const COL_DIVIDER: u32 = rgb(46, 80, 38); // #2E5026
const COL_TRACK: u32 = rgb(10, 18, 12); // #0A120C
const COL_TRACK_BORDER: u32 = rgb(72, 123, 30); // #487B1E
const COL_GREEN: u32 = rgb(118, 185, 0); // #76B900
const COL_LIME_TEXT: u32 = rgb(141, 248, 128); // #8DF880
const COL_OK_LOG: u32 = rgb(94, 166, 86); // #5EA656
const COL_CUR_LOG: u32 = rgb(184, 236, 76); // #B8EC4C
const COL_DARK_BAR_TXT: u32 = rgb(13, 21, 13); // #0D150D
const COL_WHITE: u32 = rgb(244, 246, 248);
const COL_RED: u32 = rgb(166, 40, 44);
const COL_RED_HOVER: u32 = rgb(198, 50, 55);

pub struct AppState {
    pub install_dir_str: String,
    pub dpi: i32,
    pub last_work_w: i32,
    pub last_work_h: i32,
    pub hover_close: bool,
    pub close_rect: RECT,
    pub started_at: Instant,
    pub shared: Arc<UiShared>,
    pub backbuf: BackBuffer,
    pub font_dpi: i32,
    pub cached_fonts: [HFONT; 3],
}

impl AppState {
    fn s(&self, px: i32) -> i32 {
        (px * self.dpi + 48) / 96
    }

    unsafe fn clear_fonts(&mut self) {
        for f in &mut self.cached_fonts {
            if !f.is_null() {
                DeleteObject(*f as HGDIOBJ);
                *f = std::ptr::null_mut();
            }
        }
        self.font_dpi = 0;
    }

    unsafe fn ensure_fonts(&mut self) -> [HFONT; 3] {
        if self.font_dpi != self.dpi || self.cached_fonts[0].is_null() {
            self.clear_fonts();
            self.cached_fonts = [
                make_font(self, 10, FW_BOLD),
                make_font(self, 9, FW_NORMAL),
                make_font(self, 9, FW_BOLD),
            ];
            self.font_dpi = self.dpi;
        }
        self.cached_fonts
    }
}

pub(crate) fn is_mutex_present(name: &str) -> bool {
    ofd_core::logging::is_mutex_present(name)
}

impl Drop for AppState {
    fn drop(&mut self) {
        unsafe {
            self.clear_fonts();
            self.backbuf.clear();
        }
    }
}

unsafe fn make_font(st: &AppState, pt: i32, weight: i32) -> HFONT {
    let h = -((pt * st.dpi + 36) / 72);
    let wide = to_wide("Consolas");
    CreateFontW(
        h,
        0,
        0,
        0,
        weight,
        0,
        0,
        0,
        1,
        0,
        0,
        5, // CLEARTYPE_QUALITY
        0,
        wide.as_ptr(),
    )
}

pub unsafe fn render_sfx_03e(hdc: HDC, cw: i32, ch: i32, st: &mut AppState) {
    // 1) 03E Phosphor Console dark green background + 1px outer frame
    let cr = RECT { left: 0, top: 0, right: cw, bottom: ch };
    fill_rect(hdc, cr, COL_BG);

    // 2) Subtle Matrix backdrop rain + horizontal CRT scanlines
    let t = st.started_at.elapsed().as_secs_f64();
    let px_s = st.s(1).max(1);
    let col_step = st.s(26).max(18);
    let n_cols = (cw / col_step).max(1);
    for i in 0..n_cols {
        let mx = st.s(12) + i * col_step;
        let spd = 28.0 + ((i * 11) % 22) as f64;
        let head_y = (((t * spd + (i * 37) as f64) % ((ch + st.s(40)) as f64)) as i32) - st.s(12);
        for k in 0..4i32 {
            let yy = head_y - k * st.s(11);
            if yy < st.s(2) || yy > ch - st.s(8) {
                continue;
            }
            let drop_col = match k {
                0 => rgb(52, 86, 42),
                1 => rgb(34, 58, 28),
                2 => rgb(25, 42, 22),
                _ => rgb(19, 31, 18),
            };
            let g = KATA_5X7_16[((i as usize) * 3 + (k as usize) + (t * 3.0) as usize) % 8];
            for (r, &row_bits) in g.iter().enumerate() {
                for c_i in 0..5 {
                    if (row_bits >> (4 - c_i)) & 1 != 0 {
                        let rx = mx + c_i * px_s;
                        let ry = yy + (r as i32) * px_s;
                        fill_rect(hdc, RECT { left: rx, top: ry, right: rx + px_s, bottom: ry + px_s }, drop_col);
                    }
                }
            }
        }
    }

    let scan_step = st.s(3).max(2);
    let mut sy = st.s(4);
    while sy < ch - st.s(2) {
        fill_rect(hdc, RECT { left: 1, top: sy, right: cw - 1, bottom: sy + 1 }, COL_SCANLINE);
        sy += scan_step;
    }

    draw_frame_rect(hdc, cr, COL_BORDER);

    // 3) Left 4px solid NVIDIA Green #76B900 edge stripe (03E signature)
    let left_bar_w = st.s(4).max(3);
    fill_rect(hdc, RECT { left: 0, top: 0, right: left_bar_w, bottom: ch }, COL_GREEN);

    // 4) Close [×] button top-right
    let hdr_h = st.s(30);
    let close_w = st.s(30);
    let close_rc = RECT {
        left: cw - 1 - close_w,
        top: 1,
        right: cw - 1,
        bottom: hdr_h,
    };
    st.close_rect = close_rc;
    fill_rect(
        hdc,
        close_rc,
        if st.hover_close { COL_RED_HOVER } else { COL_RED },
    );
    draw_close_x_glyph(hdc, close_rc, st.s(4), st.s(2), COL_WHITE);

    let [f_path, f_log, f_log_cur] = st.ensure_fonts();
    let f_bar = f_path;

    let pad_x = st.s(15);
    let content_r = cw - st.s(15);

    // 5) Top Path line (NO ">" prefix!) + horizontal divider #2E5026
    draw_text(
        hdc,
        &st.install_dir_str,
        RECT {
            left: pad_x,
            top: st.s(4),
            right: close_rc.left - st.s(8),
            bottom: hdr_h,
        },
        f_path,
        COL_LIME_TEXT,
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX,
    );
    let div_y = hdr_h + st.s(2);
    fill_rect(hdc, RECT { left: pad_x, top: div_y, right: content_r, bottom: div_y + 1 }, COL_DIVIDER);

    // 6) Three console unpacking rows: two [OK] + active [..] █ (ZERO ">" arrows!)
    let recent: Vec<String> = st
        .shared
        .recent_files
        .lock()
        .map(|g| g.iter().cloned().collect())
        .unwrap_or_default();
    let cur_file = st
        .shared
        .current_file
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();

    let ok1 = recent.first().cloned();
    let ok2 = recent.get(1).cloned();
    let mut ly = div_y + st.s(9);
    let row_h = st.s(18);

    if let Some(f1) = ok1 {
        draw_text(
            hdc,
            &format!("[OK] {f1}"),
            RECT { left: pad_x, top: ly, right: content_r, bottom: ly + row_h },
            f_log,
            COL_OK_LOG,
            DT_LEFT | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX,
        );
    }
    ly += row_h;

    if let Some(f2) = ok2 {
        draw_text(
            hdc,
            &format!("[OK] {f2}"),
            RECT { left: pad_x, top: ly, right: content_r, bottom: ly + row_h },
            f_log,
            COL_OK_LOG,
            DT_LEFT | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX,
        );
    }
    ly += row_h;

    let cursor_on = ((t * 3.0) as u64).is_multiple_of(2);
    let is_cancelling = st.shared.cancel.load(Ordering::Acquire);
    let base_cur = if is_cancelling {
        tr("[..] Отмена распаковки, ожидание завершения потока...", "[..] Cancelling extraction, waiting for worker...").to_string()
    } else if cur_file.is_empty() {
        tr("[..] Подготовка архива...", "[..] Preparing archive...").to_string()
    } else {
        format!("[..] {cur_file}")
    };
    let cur_txt = if cursor_on {
        format!("{base_cur} █")
    } else {
        base_cur
    };
    let cur_col = if is_cancelling { rgb(255, 198, 72) } else { COL_CUR_LOG };
    draw_text(
        hdc,
        &cur_txt,
        RECT { left: pad_x, top: ly, right: content_r, bottom: ly + row_h },
        f_log_cur,
        cur_col,
        DT_LEFT | DT_SINGLELINE | DT_PATH_ELLIPSIS | DT_NOPREFIX,
    );

    // 7) Framed 03E Bottom Progress Bar (#0A120C track, #487B1E border, #76B900 fill, #0D150D stats inside)
    let total_b = st.shared.total_bytes.load(Ordering::Relaxed).max(1);
    let done_b = st.shared.bytes_done.load(Ordering::Relaxed).min(total_b);
    let frac = (done_b as f64 / total_b as f64).clamp(0.0, 1.0);
    let pct = (frac * 100.0).floor().min(100.0) as u32;
    let mb_done = done_b / (1024 * 1024);
    let mb_tot = (total_b / (1024 * 1024)).max(1);
    let unit = tr("МБ", "MB");
    let stat_txt = format!("{pct}%  •  {mb_done}/{mb_tot} {unit}");

    let bar_rc = RECT {
        left: pad_x,
        top: ch - st.s(36),
        right: content_r,
        bottom: ch - st.s(14),
    };
    fill_rect(hdc, bar_rc, COL_TRACK);
    draw_frame_rect(hdc, bar_rc, COL_TRACK_BORDER);

    let inner_pad = st.s(2).max(2);
    let inner_w = (bar_rc.w() - inner_pad * 2).max(1);
    let fill_w = ((inner_w as f64) * frac).round() as i32;
    if fill_w > 0 {
        fill_rect(
            hdc,
            RECT {
                left: bar_rc.left + inner_pad,
                top: bar_rc.top + inner_pad,
                right: bar_rc.left + inner_pad + fill_w,
                bottom: bar_rc.bottom - inner_pad,
            },
            COL_GREEN,
        );
    }

    let stat_w = text_width(hdc, f_bar, &stat_txt);
    let text_inside_fill = fill_w >= stat_w + st.s(14);
    draw_text(
        hdc,
        &stat_txt,
        RECT {
            left: bar_rc.left + st.s(8),
            top: bar_rc.top,
            right: bar_rc.right - st.s(8),
            bottom: bar_rc.bottom,
        },
        f_bar,
        if text_inside_fill { COL_DARK_BAR_TXT } else { COL_LIME_TEXT },
        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
}

unsafe fn paint_window(hwnd: HWND, hdc_screen: HDC, st: &mut AppState) {
    let mut cr = RECT::default();
    GetClientRect(hwnd, &mut cr);
    let cw = cr.w().max(1);
    let ch = cr.h().max(1);

    let mut backbuf = std::mem::take(&mut st.backbuf);
    backbuf.paint_frame(hdc_screen, cw, ch, |mem| {
        render_sfx_03e(mem, cw, ch, st);
    });
    st.backbuf = backbuf;
}

unsafe fn get_state<'a>(hwnd: HWND) -> Option<&'a mut AppState> {
    let p = GetWindowLongPtrW(hwnd, -21) as *mut AppState;
    if p.is_null() {
        None
    } else {
        Some(&mut *p)
    }
}

fn clamp_dpi_to_work(raw_dpi: i32, work_rc: RECT) -> i32 {
    clamp_dpi_for_canvas(raw_dpi, work_rc, 520, 156, 68)
}

unsafe fn recenter_and_fit_window(hwnd: HWND, state_ptr: *mut AppState, raw_hint: i32, force_center: bool) {
    let work_rc = get_monitor_work_area(hwnd);
    let raw_dpi = if raw_hint > 0 {
        raw_hint
    } else {
        get_dpi_for_window(hwnd)
    };
    let next_dpi = clamp_dpi_to_work(raw_dpi, work_rc);
    let pos_update = {
        let st = &mut *state_ptr;
        let changed = work_rc.w() != st.last_work_w || work_rc.h() != st.last_work_h;
        if force_center || changed || next_dpi != st.dpi {
            st.dpi = next_dpi;
            st.last_work_w = work_rc.w();
            st.last_work_h = work_rc.h();
            let ww = st.s(520).min(work_rc.w().max(320));
            let wh = st.s(156).min(work_rc.h().max(120));
            let wx = work_rc.left + ((work_rc.w() - ww) / 2).max(0);
            let wy = work_rc.top + ((work_rc.h() - wh) / 2).max(0);
            Some((wx, wy, ww, wh))
        } else {
            None
        }
    };
    if let Some((wx, wy, ww, wh)) = pos_update {
        // Call SetWindowPos only after dropping `&mut AppState` so synchronous WM_SIZE/WM_WINDOWPOSCHANGED cannot alias it.
        SetWindowPos(hwnd, std::ptr::null_mut(), wx, wy, ww, wh, 0x0014);
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    if msg == WM_CREATE {
        let cs = &*(lparam as *const CREATESTRUCT);
        SetWindowLongPtrW(hwnd, -21, cs.lpCreateParams as isize);
        let state_ptr = GetWindowLongPtrW(hwnd, -21) as *mut AppState;
        if !state_ptr.is_null() {
            recenter_and_fit_window(hwnd, state_ptr, 0, true);
            SetTimer(hwnd, TIMER_UI, 33, std::ptr::null());
        }
        return 0;
    }

    let state_ptr = GetWindowLongPtrW(hwnd, -21) as *mut AppState;
    if state_ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    match msg {
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => {
            let def = DefWindowProcW(hwnd, msg, wparam, lparam);
            if def == HTCLIENT {
                let mut pt = POINT {
                    x: (lparam as i16) as i32,
                    y: ((lparam >> 16) as i16) as i32,
                };
                ScreenToClient(hwnd, &mut pt);
                let st = &*state_ptr;
                if pt.y >= 0 && pt.y < st.s(34) && !st.close_rect.contains(pt.x, pt.y) {
                    return HTCAPTION;
                }
            }
            def
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as i32;
            if new_dpi > 0 {
                let suggested = &*(lparam as *const RECT);
                let work_rc = get_monitor_work_area_for_rect(hwnd, suggested);
                let eff_dpi = clamp_dpi_to_work(new_dpi, work_rc);
                let (ww, wh, wx, wy) = {
                    let st = &mut *state_ptr;
                    st.dpi = eff_dpi;
                    st.last_work_w = work_rc.w();
                    st.last_work_h = work_rc.h();
                    let ww = st.s(520).min(work_rc.w().max(320));
                    let wh = st.s(156).min(work_rc.h().max(120));
                    let max_x = (work_rc.right - ww).max(work_rc.left);
                    let max_y = (work_rc.bottom - wh).max(work_rc.top);
                    let wx = suggested.left.clamp(work_rc.left, max_x);
                    let wy = suggested.top.clamp(work_rc.top, max_y);
                    (ww, wh, wx, wy)
                };
                SetWindowPos(
                    hwnd,
                    std::ptr::null_mut(),
                    wx,
                    wy,
                    ww,
                    wh,
                    0x0014,
                );
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_DISPLAYCHANGE => {
            recenter_and_fit_window(hwnd, state_ptr, 0, true);
            0
        }
        WM_SETTINGCHANGE => {
            recenter_and_fit_window(hwnd, state_ptr, 0, false);
            0
        }
        WM_SETCURSOR => {
            let hover_close = (&*state_ptr).hover_close;
            if (lparam & 0xFFFF) == 1 && hover_close {
                SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_HAND as *const u16));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let x = (lparam as i16) as i32;
            let y = ((lparam >> 16) as i16) as i32;
            let hv = {
                let st = &mut *state_ptr;
                let hv = st.close_rect.contains(x, y);
                if hv != st.hover_close {
                    st.hover_close = hv;
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                hv
            };
            if hv {
                ofd_core::gdi_shared::track_mouse_leave(hwnd);
            }
            0
        }
        0x02A3 /* WM_MOUSELEAVE */ | 0x00A0 /* WM_NCMOUSEMOVE */ => {
            let st = &mut *state_ptr;
            if st.hover_close {
                st.hover_close = false;
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            if msg == 0x00A0 {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            } else {
                0
            }
        }
        WM_LBUTTONDOWN => {
            let x = (lparam as i16) as i32;
            let y = ((lparam >> 16) as i16) as i32;
            let mut destroy_now = false;
            {
                let st = &*state_ptr;
                if st.close_rect.contains(x, y) {
                    if st.shared.done.load(Ordering::Acquire) {
                        destroy_now = true;
                    } else {
                        st.shared.cancel.store(true, Ordering::Release);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                }
            }
            if destroy_now {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_TIMER => {
            if IsIconic(hwnd) == 0 {
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            let done = (&*state_ptr).shared.done.load(Ordering::Acquire);
            if done {
                AllowSetForegroundWindow(0xFFFF_FFFF);
                DestroyWindow(hwnd);
            }
            0
        }
        WM_APP_DONE => {
            AllowSetForegroundWindow(0xFFFF_FFFF);
            DestroyWindow(hwnd);
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            if let Some(st) = get_state(hwnd) {
                paint_window(hwnd, hdc, st);
            }
            EndPaint(hwnd, &ps);
            0
        }
        WM_CLOSE => {
            let destroy_now = {
                let st = &*state_ptr;
                if st.shared.done.load(Ordering::Acquire) {
                    true
                } else {
                    st.shared.cancel.store(true, Ordering::Release);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    false
                }
            };
            if destroy_now {
                DestroyWindow(hwnd);
            }
            0
        }
        0x0011 /* WM_QUERYENDSESSION */ => {
            let st = &*state_ptr;
            if !st.shared.done.load(Ordering::Acquire) {
                st.shared.cancel.store(true, Ordering::Release);
                return 0; // Defer OS shutdown briefly so extraction worker stops & unpack cleanup runs cleanly
            }
            1
        }
        WM_DESTROY => {
            let st = &mut *state_ptr;
            st.shared.window_alive.store(false, Ordering::Release);
            st.backbuf.clear();
            KillTimer(hwnd, TIMER_UI);
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

pub fn run_gui_unpack(exe_path: PathBuf, meta: SfxMeta, forwarded_args: Vec<String>, report_path: Option<&std::path::Path>) -> i32 {
    let shared = UiShared::new();

    let state = Box::new(AppState {
        install_dir_str: meta.install_dir.to_string_lossy().to_string(),
        dpi: 96,
        last_work_w: 0,
        last_work_h: 0,
        hover_close: false,
        close_rect: RECT::default(),
        started_at: Instant::now(),
        shared: Arc::clone(&shared),
        backbuf: BackBuffer::default(),
        font_dpi: 0,
        cached_fonts: [std::ptr::null_mut(); 3],
    });

    let bg_handle = unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let cls_name = to_wide("OpenFrankenDriverSfx03EW");
        let hicon = LoadIconW(hinst, 101usize as *const u16);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0x0003,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: hicon,
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW as *const u16),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: cls_name.as_ptr(),
            hIconSm: hicon,
        };
        RegisterClassExW(&wc);

        let ww = 520;
        let wh = 156;
        let sx = GetSystemMetrics(SM_CXSCREEN);
        let sy = GetSystemMetrics(SM_CYSCREEN);
        let wx = ((sx - ww) / 2).max(20);
        let wy = ((sy - wh) / 2).max(20);

        let title = to_wide(&format!("openfrankendriver {}", meta.version));
        let ptr = Box::into_raw(state);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            cls_name.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            wx,
            wy,
            ww,
            wh,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            ptr as *mut c_void,
        );
        if hwnd.is_null() {
            let _ = Box::from_raw(ptr);
            return 1;
        }
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            20,
            &dark as *const i32 as *const c_void,
            std::mem::size_of::<i32>() as u32,
        );

        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        let hwnd_raw = hwnd as usize;
        let shared_bg = Arc::clone(&shared);
        let meta_bg = meta.clone();
        let handle = std::thread::spawn(move || {
            match extract_archive(&exe_path, &meta_bg, &shared_bg) {
                Ok(()) => {}
                Err(e) => {
                    log_sfx_line(&format!("Extract failed: {e}"));
                    if let Ok(mut err_g) = shared_bg.error.lock() {
                        *err_g = Some(e);
                    }
                }
            }
            shared_bg.done.store(true, Ordering::Release);
            if shared_bg.window_alive.load(Ordering::Acquire) {
                PostMessageW(hwnd_raw as HWND, WM_APP_DONE, 0, 0);
            }
        });

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = Box::from_raw(ptr);
        handle
    };

    let _ = bg_handle.join();

    if shared.cancel.load(Ordering::Acquire) {
        cleanup_partial_unpack_dir(&meta.install_dir);
        ofd_core::cli::write_json_report(
            report_path,
            "sfx-extract-cancelled",
            false,
            1,
            &meta.version,
            &[],
            &[tr("Распаковка отменена пользователем.", "Extraction cancelled by user.").to_string()],
        );
        return 1;
    }
    if let Ok(guard) = shared.error.lock() {
        if let Some(ref err) = *guard {
            let err_msg = err.clone();
            drop(guard);
            cleanup_partial_unpack_dir(&meta.install_dir);
            ofd_core::cli::write_json_report(
                report_path,
                "sfx-extract-error",
                false,
                1,
                &meta.version,
                &[],
                &[err_msg.clone()],
            );
            show_error_msg(
                &err_msg,
                tr("openfrankendriver — Ошибка распаковки", "openfrankendriver — Extraction Error"),
            );
            return 1;
        }
    }

    let setup_exe = meta.install_dir.join("setup.exe");
    let wait_for_report = report_path.is_some();
    unsafe {
        AllowSetForegroundWindow(0xFFFF_FFFF);
    }
    let mut cmd = Command::new(&setup_exe);
    cmd.current_dir(&meta.install_dir)
        .env("OFD_SFX_PARENT", "1")
        .args(&forwarded_args);
    if wait_for_report {
        cmd.env("OFD_SFX_OWNS_CLEANUP", "1");
    }
    match cmd.spawn()
    {
        Ok(mut child) => {
            unsafe {
                AllowSetForegroundWindow(child.id());
            }
            // Hold _sfx_mutex alive up to 120s until setup.exe acquires OpenFrankenDriver_SetupMutex (or exits),
            // eliminating the single-instance race window between SFX exit and setup startup.
            let setup_mutex_w = to_wide(SETUP_MUTEX);
            let mut acquired = false;
            for _ in 0..4800 {
                let mutex_handle = unsafe {
                    OwnedHandle::new(OpenMutexW(0x0010_0000 /* SYNCHRONIZE */, 0, setup_mutex_w.as_ptr()))
                };
                if mutex_handle.is_some() {
                    acquired = true;
                    break;
                }
                if let Ok(Some(st)) = child.try_wait() {
                    let code = st.code().unwrap_or(1);
                    if !st.success() {
                        log_sfx_line(&format!("setup.exe exited early with code {code} before acquiring SETUP_MUTEX"));
                    } else {
                        log_sfx_line("setup.exe completed before acquiring SETUP_MUTEX; cleaning up unpack dir");
                    }
                    cleanup_partial_unpack_dir(&meta.install_dir);
                    return code;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            if !acquired {
                if let Ok(Some(st)) = child.try_wait() {
                    let code = st.code().unwrap_or(1);
                    cleanup_partial_unpack_dir(&meta.install_dir);
                    return code;
                }
                let _ = child.kill();
                let _ = child.wait();
                cleanup_partial_unpack_dir(&meta.install_dir);
                let msg = tr(
                    "setup.exe не ответил в течение 120 секунд (возможна блокировка антивирусом).",
                    "setup.exe did not initialize within 120 seconds (possible antivirus block).",
                );
                log_sfx_line(&format!("TIMEOUT: {msg}"));
                ofd_core::cli::write_json_report(
                    report_path,
                    "sfx-launch-error",
                    false,
                    1,
                    &meta.version,
                    &[],
                    &[msg.to_string()],
                );
                show_error_msg(msg, "openfrankendriver");
                return 1;
            }
            if wait_for_report {
                let code = child.wait().map(|st| st.code().unwrap_or(1)).unwrap_or(1);
                cleanup_partial_unpack_dir(&meta.install_dir);
                return code;
            }
            0
        }
        Err(e) => {
            cleanup_partial_unpack_dir(&meta.install_dir);
            let msg = format!("{}: {e}", tr("Ошибка запуска setup.exe", "Failed to launch setup.exe"));
            ofd_core::cli::write_json_report(
                report_path,
                "sfx-launch-error",
                false,
                1,
                &meta.version,
                &[],
                &[msg],
            );
            show_error_msg(
                &format!(
                    "{} {}:\n{e}",
                    tr("Не удалось запустить", "Failed to launch"),
                    setup_exe.display()
                ),
                tr("openfrankendriver — Ошибка запуска", "openfrankendriver — Launch Error"),
            );
            1
        }
    }
}
