//! Pure Win32 API + double-buffered GDI / GDI+ GUI (PerMonitorV2 DPI aware).
//! Resilient to GPU display-stack restarts during pnputil driver installation.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

mod gdi;
mod mascot_physics;
mod mascot_render;
mod screens;
mod showcase_v12;
mod sidebar;
mod state;
#[cfg(test)]
mod tests;
mod win_ffi;

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ofd_core::gdi_shared::clamp_dpi_for_canvas;

use crate::gpu::{PackageMeta, SystemSummary};
use crate::i18n::tr;
use crate::installer::{self, InstallOptions};
use crate::slides::SlideItem;
use crate::uninstaller;
use crate::win32;

use gdi::*;
use mascot_physics::*;
use screens::*;
use sidebar::*;
use state::*;
use win_ffi::*;

pub(crate) use state::ComponentAvailability;

pub fn run_gui(
    pkg_root: PathBuf,
    meta: PackageMeta,
    sys: SystemSummary,
    avail: ComponentAvailability,
    slides: Vec<SlideItem>,
    start_uninstall: bool,
    initial_opts: InstallOptions,
) -> i32 {
    unsafe {
        let mut gp_token: usize = 0;
        let gp_in = GdiplusStartupInput {
            gdiplus_version: 1,
            debug_event_callback: 0,
            suppress_background_thread: 0,
            suppress_external_codecs: 0,
        };
        if GdiplusStartup(&mut gp_token, &gp_in, std::ptr::null_mut()) != 0 {
            win32::log_line("ERROR: GdiplusStartup failed.");
            return 1;
        }

        let worker = Arc::new(Mutex::new(WorkerProgress {
            percent: 0,
            status: String::new(),
            crt_lines: Vec::new(),
            install_res: None,
            uninstall_res: None,
        }));

        let initial_screen = if start_uninstall {
            Screen::UninstallConfirm
        } else {
            Screen::Components
        };

        let mut initial_opts = initial_opts;
        initial_opts.install_nvcpl &= avail.nvcpl;
        initial_opts.install_hdaudio &= avail.hdaudio;
        initial_opts.install_physx &= avail.physx;
        initial_opts.install_nvpi &= avail.nvpi;
        initial_opts.install_vcpp &= avail.vcpp;

        let init_word_idx = if start_uninstall { 3 } else { 0 };
        let init_ms = win32::tick_count();
        let state = Box::new(AppState {
            pkg_root: pkg_root.clone(),
            meta,
            sys,
            avail,
            opts: initial_opts,
            slides,
            slide_idx: 0,
            slide_visual_pos: 0.0,
            card_from_idx: 0,
            card_to_idx: 0,
            card_morph_t: 1.0,
            card_morph_fwd: true,
            showcase_rc: RECT::default(),
            swipe_active: false,
            swipe_start_x: 0.0,
            swipe_start_y: 0.0,
            swipe_dx: 0.0,
            swipe_dy: 0.0,
            swipe_max_dist: 0.0,
            swipe_switched: false,
            card_x: 0.0,
            card_y: 0.0,
            card_vx: 0.0,
            card_vy: 0.0,
            last_jelly_ms: init_ms,
            last_paint_ms: init_ms,
            showcase_dib: showcase_v12::ShowcaseDibCache::default(),
            backbuf_bmp: std::ptr::null_mut(),
            backbuf_w: 0,
            backbuf_h: 0,
            fonts: FontCache::default(),
            dots_track_rc: RECT::default(),
            dots_first_cx: 0.0,
            dots_step_x: 0.0,
            dots_dragging: false,
            dots_hover_idx: None,
            screen: initial_screen,
            dpi: 96,
            last_work_w: 0,
            last_work_h: 0,
            hover: HitId::None,
            hits: Vec::new(),
            progress: 0,
            status_text: String::new(),
            install_report: None,
            error_text: None,
            uninstall_reboot: false,
            uninstall_succeeded: false,
            worker,
            window_alive: Arc::new(AtomicBool::new(true)),
            should_reboot_on_exit: false,
            started_in_uninstall: start_uninstall,
            crt_tab: 0,
            crt_stream: String::new(),
            crt_stream_epoch: 0,
            crt_char_phases: Vec::new(),
            crt_revealed_chars: 0,
            crt_wrap_cache_key: (usize::MAX, 0, 0, 0),
            crt_wrap_cache: Vec::new(),
            crt_blink_on: true,
            install_start_ms: None,
            install_end_ms: None,
            copied_until_ms: 0,
            anim_start_ms: init_ms,
            morph_start_ms: 0,
            morph_from_idx: init_word_idx,
            morph_to_idx: init_word_idx,
            stage_fx_variant: 1,
            cat: CatState::new(init_ms),
        });

        let hinst = GetModuleHandleW(std::ptr::null());
        let cls_name = to_wide("OpenFrankenDriverBetaSetupWnd");
        let hicon = LoadIconW(hinst, 101usize as *const u16);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0x0003, // CS_HREDRAW | CS_VREDRAW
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

        let style = WS_BORDERLESS_SQUARE;
        let work_rc = get_monitor_work_area(std::ptr::null_mut());
        let ww = 900.min(work_rc.w().max(320));
        let wh = 580.min(work_rc.h().max(240));
        let wx = work_rc.left + ((work_rc.w() - ww) / 2).max(0);
        let wy = work_rc.top + ((work_rc.h() - wh) / 2).max(0);

        let title = to_wide(&format!(
            "openfrankendriver {}",
            state.meta.driver_version
        ));
        let ptr = Box::into_raw(state);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            cls_name.as_ptr(),
            title.as_ptr(),
            style,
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
            GdiplusShutdown(gp_token);
            MessageBoxW(std::ptr::null_mut(), to_wide(tr("Не удалось создать окно установки.", "Failed to create installer window.")).as_ptr(), to_wide("openfrankendriver").as_ptr(), MB_OK | MB_ICONERROR);
            return 1;
        }

        // Force square corners even on Windows 11 (DWMWA_WINDOW_CORNER_PREFERENCE = 33, DWMWCP_DONOTROUND = 1)
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, 20, &dark as *const i32 as *const c_void, 4);
        let corner_square: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, 33, &corner_square as *const i32 as *const c_void, 4);

        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);
        bring_window_to_front_once(hwnd);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let state_back = Box::from_raw(ptr);
        let reboot = state_back.should_reboot_on_exit;
        let uninstall_ok = state_back.uninstall_succeeded;
        let had_error = state_back.error_text.is_some();
        drop(state_back);
        GdiplusShutdown(gp_token);

        if uninstall_ok {
            uninstaller::schedule_self_cleanup_if_installed(reboot);
        }
        if std::env::var_os("OFD_SFX_OWNS_CLEANUP").is_none() {
            installer::schedule_temp_unpack_cleanup_if_sfx(&pkg_root, reboot);
        }
        if reboot {
            win32::reboot_system_now();
        }
        if had_error { 1 } else { msg.wParam as i32 }
    }
}

unsafe fn bring_window_to_front_once(hwnd: HWND) {
    const HWND_TOPMOST: HWND = -1isize as HWND;
    const HWND_NOTOPMOST: HWND = -2isize as HWND;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const SWP_SHOWWINDOW: u32 = 0x0040;

    let _ = BringWindowToTop(hwnd);
    let _ = SetForegroundWindow(hwnd);
    let fg = GetForegroundWindow();
    if fg != hwnd && !fg.is_null() {
        let fg_tid = GetWindowThreadProcessId(fg, std::ptr::null_mut());
        let cur_tid = GetCurrentThreadId();
        let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
        let _ = SetForegroundWindow(hwnd);
        let _ = BringWindowToTop(hwnd);
        let _ = SetActiveWindow(hwnd);
        let _ = SetFocus(hwnd);
        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, 0);
        }
    }
    // Non-sticky one-shot Z-order bump: raise above all windows once, then drop TOPMOST immediately.
    let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
    let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
}

unsafe fn get_state<'a>(hwnd: HWND) -> Option<&'a mut AppState> {
    let p = GetWindowLongPtrW(hwnd, -21 /* GWLP_USERDATA */) as *mut AppState;
    if p.is_null() { None } else { Some(&mut *p) }
}

fn clamp_dpi_to_work(raw_dpi: i32, work_rc: RECT) -> i32 {
    clamp_dpi_for_canvas(raw_dpi, work_rc, 900, 580, 68)
}

fn rescale_cat_for_dpi(st: &mut AppState, prev_dpi: i32, next_dpi: i32) {
    if !st.cat.rain_init || prev_dpi <= 0 || next_dpi <= 0 || prev_dpi == next_dpi {
        return;
    }
    let ratio = (next_dpi as f64) / (prev_dpi as f64);
    st.cat.x *= ratio;
    st.cat.y *= ratio;
    st.cat.target_x *= ratio;
    st.cat.hop_from_x *= ratio;
    st.cat.hop_from_y *= ratio;
    st.cat.paw_tip_x *= ratio;
    st.cat.paw_tip_y *= ratio;
    st.cat.jump_y *= ratio;
    for ry in &mut st.cat.rain_y {
        *ry *= ratio;
    }
    for s in &mut st.cat.shards {
        s.x *= ratio;
        s.y *= ratio;
        s.tx *= ratio;
        s.ty *= ratio;
    }
}

unsafe fn recenter_and_fit_window(hwnd: HWND, state_ptr: *mut AppState, raw_dpi_hint: i32, force_center: bool) {
    let work_rc = get_monitor_work_area(hwnd);
    let raw_dpi = if raw_dpi_hint > 0 {
        raw_dpi_hint
    } else {
        GetDpiForWindow(hwnd) as i32
    };
    let next_dpi = clamp_dpi_to_work(raw_dpi, work_rc);
    let pos_update = {
        let st = &mut *state_ptr;
        let work_changed = work_rc.w() != st.last_work_w || work_rc.h() != st.last_work_h;
        if force_center || work_changed || next_dpi != st.dpi {
            let prev_dpi = st.dpi;
            st.dpi = next_dpi;
            rescale_cat_for_dpi(st, prev_dpi, next_dpi);
            st.last_work_w = work_rc.w();
            st.last_work_h = work_rc.h();
            let ww = st.s(900);
            let wh = st.s(580);
            if !st.cat.rain_init {
                let dg = DeskGeometry::for_sidebar(st.s(284), wh.max(st.s(420)), st.dpi, st.s(22), st.s(10));
                st.cat.x = dg.sleep_x;
                st.cat.y = dg.sleep_y;
                st.cat.hop_from_x = dg.sleep_x;
                st.cat.hop_from_y = dg.sleep_y;
            }
            let wx = work_rc.left + ((work_rc.w() - ww) / 2).max(0);
            let wy = work_rc.top + ((work_rc.h() - wh) / 2).max(0);
            Some((wx, wy, ww, wh))
        } else {
            None
        }
    };
    if let Some((wx, wy, ww, wh)) = pos_update {
        // Call SetWindowPos after dropping `&mut AppState` so synchronous WM_SIZE/WM_WINDOWPOSCHANGED cannot alias it.
        SetWindowPos(hwnd, std::ptr::null_mut(), wx, wy, ww, wh, 0x0014 /* SWP_NOZORDER | SWP_NOACTIVATE */);
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

unsafe fn sync_hover_from_cursor(hwnd: HWND, st: &mut AppState) {
    let mut pt = POINT { x: -1, y: -1 };
    let mut cr = RECT::default();
    if GetCursorPos(&mut pt) != 0 && ScreenToClient(hwnd, &mut pt) != 0 && GetClientRect(hwnd, &mut cr) != 0 && cr.contains(pt.x, pt.y) {
        let hit = hit_test(&st.hits, pt.x, pt.y);
        st.hover = hit;
        st.dots_hover_idx = if hit == HitId::DotTrack && !st.slides.is_empty() {
            Some(st.dot_index_for_x(pt.x))
        } else {
            None
        };
    } else {
        st.hover = HitId::None;
        st.dots_hover_idx = None;
    }
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize {
    if msg == WM_CREATE {
        let cs = &*(lparam as *const CREATESTRUCT);
        SetWindowLongPtrW(hwnd, -21, cs.lpCreateParams as isize);
        let state_ptr = GetWindowLongPtrW(hwnd, -21) as *mut AppState;
        if !state_ptr.is_null() {
            recenter_and_fit_window(hwnd, state_ptr, 0, true);
            SetTimer(hwnd, TIMER_CRT, 500, std::ptr::null());
            SetTimer(hwnd, TIMER_ANIM, 33, std::ptr::null());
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
                if pt.y >= 0 && pt.y < st.s(36) && hit_test(&st.hits, pt.x, pt.y) == HitId::None {
                    return HTCAPTION;
                }
            }
            def
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam & 0xFFFF) as i32;
            let work_rc = get_monitor_work_area(hwnd);
            let clamped = clamp_dpi_to_work(new_dpi, work_rc);
            if clamped != new_dpi {
                recenter_and_fit_window(hwnd, state_ptr, new_dpi, true);
            } else if new_dpi > 0 {
                let (wx, wy, ww, wh) = {
                    let st = &mut *state_ptr;
                    let prev_dpi = st.dpi;
                    st.dpi = new_dpi;
                    rescale_cat_for_dpi(st, prev_dpi, new_dpi);
                    st.last_work_w = work_rc.w();
                    st.last_work_h = work_rc.h();
                    let ww = st.s(900);
                    let wh = st.s(580);
                    let suggested = &*(lparam as *const RECT);
                    let max_x = (work_rc.right - ww).max(work_rc.left);
                    let max_y = (work_rc.bottom - wh).max(work_rc.top);
                    let wx = suggested.left.clamp(work_rc.left, max_x);
                    let wy = suggested.top.clamp(work_rc.top, max_y);
                    (wx, wy, ww, wh)
                };
                SetWindowPos(hwnd, std::ptr::null_mut(), wx, wy, ww, wh, 0x0014);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_DISPLAYCHANGE => {
            recenter_and_fit_window(hwnd, state_ptr, 0, false);
            0
        }
        WM_SETTINGCHANGE => {
            recenter_and_fit_window(hwnd, state_ptr, 0, false);
            0
        }
        WM_SIZE => {
            InvalidateRect(hwnd, std::ptr::null(), 0);
            0
        }
        WM_SETCURSOR => {
            let st = &*state_ptr;
            if (lparam & 0xFFFF) == 1 && (!matches!(st.hover, HitId::None | HitId::DisabledClose) || st.dots_dragging) {
                SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_HAND as *const u16));
                return 1;
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            let x = (lparam as i16) as i32;
            let y = ((lparam >> 16) as i16) as i32;
            let (handled, need_update) = {
                let st = &mut *state_ptr;
                if st.dots_dragging {
                    st.set_slide_scrub(hwnd, x, false);
                    st.dots_hover_idx = Some(st.dot_index_for_x(x));
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    let now_ms = win32::tick_count();
                    (true, now_ms.saturating_sub(st.last_paint_ms) >= 14)
                } else if st.swipe_active {
                    let scale_f = (st.dpi as f64) / 96.0;
                    st.swipe_dx = (x as f64 - st.swipe_start_x) / scale_f;
                    st.swipe_dy = (y as f64 - st.swipe_start_y) / scale_f;
                    let dist = st.swipe_dx.hypot(st.swipe_dy);
                    if dist > st.swipe_max_dist {
                        st.swipe_max_dist = dist;
                    }
                    if !st.swipe_switched && !st.slides.is_empty() {
                        let edge_pad = st.s(20);
                        let n = st.slides.len();
                        if (x <= st.showcase_rc.left + edge_pad && st.swipe_dx < -8.0) || st.swipe_dx <= -95.0 {
                            let next = (st.slide_idx + 1) % n;
                            st.switch_slide_dir(hwnd, next, true);
                            st.swipe_switched = true;
                            st.swipe_dx = 0.0;
                            st.swipe_dy = 0.0;
                        } else if (x >= st.showcase_rc.right - edge_pad && st.swipe_dx > 8.0) || st.swipe_dx >= 95.0 {
                            let prev = if st.slide_idx == 0 { n - 1 } else { st.slide_idx - 1 };
                            st.switch_slide_dir(hwnd, prev, false);
                            st.swipe_switched = true;
                            st.swipe_dx = 0.0;
                            st.swipe_dy = 0.0;
                        }
                    }
                    let now_ms = win32::tick_count();
                    if now_ms > st.last_jelly_ms {
                        let dt = (now_ms - st.last_jelly_ms) as f64 * 0.001;
                        st.last_jelly_ms = now_ms;
                        st.tick_showcase_jelly(dt);
                    }
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    (true, now_ms.saturating_sub(st.last_paint_ms) >= 14)
                } else {
                    let hit = hit_test(&st.hits, x, y);
                    let hover_dot = if hit == HitId::DotTrack && !st.slides.is_empty() {
                        Some(st.dot_index_for_x(x))
                    } else {
                        None
                    };
                    if hit != st.hover || hover_dot != st.dots_hover_idx {
                        st.hover = hit;
                        st.dots_hover_idx = hover_dot;
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    (false, false)
                }
            };
            if handled && need_update {
                UpdateWindow(hwnd);
            }
            0
        }
        WM_LBUTTONDOWN => {
            let x = (lparam as i16) as i32;
            let y = ((lparam >> 16) as i16) as i32;
            enum ClickAct { None, Capture, Destroy }
            let act = {
                let st = &mut *state_ptr;
                let hit = hit_test(&st.hits, x, y);
                if hit == HitId::DotTrack && st.screen == Screen::Installing && !st.slides.is_empty() {
                    st.dots_dragging = true;
                    st.set_slide_scrub(hwnd, x, true);
                    st.dots_hover_idx = Some(st.dot_index_for_x(x));
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    ClickAct::Capture
                } else if hit == HitId::ShowcaseArea && st.screen == Screen::Installing && !st.slides.is_empty() {
                    st.swipe_active = true;
                    st.swipe_start_x = x as f64;
                    st.swipe_start_y = y as f64;
                    st.swipe_dx = 0.0;
                    st.swipe_dy = 0.0;
                    st.swipe_max_dist = 0.0;
                    st.swipe_switched = false;
                    st.last_jelly_ms = win32::tick_count();
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                    ClickAct::Capture
                } else if hit == HitId::None {
                    let cx = st.cat.x;
                    let cy = st.cat.y + st.cat.jump_y - (st.s(18) as f64);
                    if ((x as f64) - cx).hypot((y as f64) - cy) <= (st.s(46) as f64) {
                        poke_cat(hwnd, st);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    ClickAct::None
                } else if handle_click(hwnd, st, hit) {
                    ClickAct::Destroy
                } else {
                    ClickAct::None
                }
            };
            match act {
                ClickAct::Capture => { SetCapture(hwnd); }
                ClickAct::Destroy => { DestroyWindow(hwnd); }
                ClickAct::None => {}
            }
            0
        }
        WM_LBUTTONUP => {
            let (was_dots, was_swipe) = {
                let st = &mut *state_ptr;
                let d = st.dots_dragging;
                let s = st.swipe_active;
                if d {
                    st.dots_dragging = false;
                }
                if s {
                    if !st.swipe_switched && !st.slides.is_empty() {
                        let n = st.slides.len();
                        if st.swipe_max_dist < 6.0 || st.swipe_dx <= -55.0 {
                            let next = (st.slide_idx + 1) % n;
                            st.switch_slide_dir(hwnd, next, true);
                        } else if st.swipe_dx >= 55.0 {
                            let prev = if st.slide_idx == 0 { n - 1 } else { st.slide_idx - 1 };
                            st.switch_slide_dir(hwnd, prev, false);
                        }
                    }
                    st.card_vx *= 0.25;
                    st.card_vy *= 0.25;
                    st.swipe_active = false;
                    st.swipe_dx = 0.0;
                    st.swipe_dy = 0.0;
                }
                (d, s)
            };
            if was_dots || was_swipe {
                ReleaseCapture();
                let st = &mut *state_ptr;
                sync_hover_from_cursor(hwnd, st);
                if was_dots {
                    SetTimer(hwnd, TIMER_SLIDE, 9000, std::ptr::null());
                }
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_CAPTURECHANGED => {
            let st = &mut *state_ptr;
            if st.dots_dragging || st.swipe_active {
                st.dots_dragging = false;
                st.swipe_active = false;
                st.swipe_dx = 0.0;
                st.swipe_dy = 0.0;
                sync_hover_from_cursor(hwnd, st);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_KEYDOWN => {
            let mut should_destroy = false;
            {
                let st = &mut *state_ptr;
                if st.screen == Screen::Installing && !st.slides.is_empty() {
                    let n = st.slides.len();
                    if wparam == VK_LEFT {
                        let prev = if st.slide_idx == 0 { n - 1 } else { st.slide_idx - 1 };
                        st.switch_slide_dir(hwnd, prev, false);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    } else if wparam == VK_RIGHT {
                        let next = (st.slide_idx + 1) % n;
                        st.switch_slide_dir(hwnd, next, true);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                } else if wparam == VK_ESCAPE && matches!(st.screen, Screen::Components | Screen::Done | Screen::UninstallConfirm | Screen::UninstallDone) {
                    should_destroy = true;
                } else if wparam == VK_RETURN {
                    match st.screen {
                        Screen::Components => { should_destroy = handle_click(hwnd, st, HitId::BtnInstall); }
                        Screen::UninstallConfirm => { should_destroy = handle_click(hwnd, st, HitId::BtnUninstallConfirm); }
                        Screen::Done => { should_destroy = handle_click(hwnd, st, HitId::BtnDonePrimary); }
                        Screen::UninstallDone => {
                            let hit = if st.uninstall_reboot && st.error_text.is_none() {
                                HitId::BtnDonePrimary
                            } else {
                                HitId::BtnDoneClose
                            };
                            should_destroy = handle_click(hwnd, st, hit);
                        }
                        Screen::Installing | Screen::Uninstalling => {}
                    }
                }
            }
            if should_destroy {
                DestroyWindow(hwnd);
            }
            0
        }
        WM_TIMER => {
            if wparam == TIMER_POLL {
                poll_worker(hwnd, state_ptr);
                return 0;
            }
            let st = &mut *state_ptr;
            if wparam == TIMER_SLIDE && st.screen == Screen::Installing && !st.slides.is_empty() {
                let next = (st.slide_idx + 1) % st.slides.len();
                st.switch_slide_dir(hwnd, next, true);
                if IsIconic(hwnd) == 0 {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            } else if wparam == TIMER_CRT {
                st.crt_blink_on = !st.crt_blink_on;
                if IsIconic(hwnd) == 0 {
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
            } else if wparam == TIMER_ANIM {
                if IsIconic(hwnd) != 0 {
                    return 0;
                }
                st.advance_crt_typewriter();
                st.tick_slide_pill();
                let now_ms = win32::tick_count();
                let dt = if st.last_jelly_ms == 0 || now_ms <= st.last_jelly_ms {
                    0.033
                } else {
                    (now_ms - st.last_jelly_ms) as f64 * 0.001
                };
                st.last_jelly_ms = now_ms;
                st.tick_showcase_jelly(dt);
                tick_cat_and_matrix(hwnd, st);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_APP_WORKER => {
            poll_worker(hwnd, state_ptr);
            0
        }
        WM_CLOSE => {
            let can_close = !matches!((&*state_ptr).screen, Screen::Installing | Screen::Uninstalling);
            if !can_close {
                return 0; // Block closing mid-driver swap so Windows isn't left half-installed
            }
            DestroyWindow(hwnd);
            0
        }
        0x0011 /* WM_QUERYENDSESSION */ => {
            if matches!((&*state_ptr).screen, Screen::Installing | Screen::Uninstalling) {
                return 0; // Defer OS shutdown/logoff mid-driver swap
            }
            1
        }
        WM_DESTROY => {
            let st = &mut *state_ptr;
            st.window_alive.store(false, Ordering::Release);
            st.fonts.clear();
            if !st.backbuf_bmp.is_null() {
                DeleteObject(st.backbuf_bmp as HGDIOBJ);
                st.backbuf_bmp = std::ptr::null_mut();
                st.backbuf_w = 0;
                st.backbuf_h = 0;
            }
            KillTimer(hwnd, TIMER_SLIDE);
            KillTimer(hwnd, TIMER_POLL);
            KillTimer(hwnd, TIMER_CRT);
            KillTimer(hwnd, TIMER_ANIM);
            PostQuitMessage(0);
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
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn hit_test(hits: &[HitRect], x: i32, y: i32) -> HitId {
    for h in hits.iter().rev() {
        if h.rect.contains(x, y) {
            return h.id;
        }
    }
    HitId::None
}

unsafe fn handle_click(hwnd: HWND, st: &mut AppState, hit: HitId) -> bool {
    match hit {
        HitId::BtnCopyLog => {
            let live_txt = win32::get_live_log_text();
            if win32::set_clipboard_unicode(hwnd, &live_txt) {
                st.copied_until_ms = win32::tick_count().saturating_add(2000);
            }
        }
        HitId::BtnGitHub => {
            let op = to_wide("open");
            let url = to_wide("https://github.com/lnp/OpenFrankenDriver");
            ShellExecuteW(hwnd, op.as_ptr(), url.as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOW);
            return false;
        }
        HitId::BtnWinMin => {
            ShowWindow(hwnd, SW_MINIMIZE);
            return false;
        }
        HitId::BtnWinClose => {
            if !matches!(st.screen, Screen::Installing | Screen::Uninstalling) {
                return true;
            }
        }
        HitId::TabCrtSys => {
            st.crt_tab = 0;
        }
        HitId::TabCrtLog => {
            st.crt_tab = 1;
        }
        HitId::ChkNvcpl => {
            if st.avail.nvcpl {
                st.opts.install_nvcpl = !st.opts.install_nvcpl;
            }
        }
        HitId::ChkHdaudio => {
            if st.avail.hdaudio {
                st.opts.install_hdaudio = !st.opts.install_hdaudio;
            }
        }
        HitId::ChkPhysx => {
            if st.avail.physx {
                st.opts.install_physx = !st.opts.install_physx;
            }
        }
        HitId::ChkVcpp => {
            if st.avail.vcpp {
                st.opts.install_vcpp = !st.opts.install_vcpp;
            }
        }
        HitId::ChkNvpi => {
            if st.avail.nvpi {
                st.opts.install_nvpi = !st.opts.install_nvpi;
            }
        }
        HitId::ChkClean => st.opts.clean_install = !st.opts.clean_install,
        HitId::ChkBlockWu => st.opts.block_wu = !st.opts.block_wu,
        HitId::BtnCancel => {
            return true;
        }
        HitId::BtnUninstallBack => {
            if st.started_in_uninstall {
                return true;
            }
            st.screen = Screen::Components;
        }
        HitId::BtnInstall => {
            start_install_worker(hwnd, st);
        }
        HitId::BtnUninstallConfirm => {
            start_uninstall_worker(hwnd, st);
        }
        HitId::BtnDonePrimary => {
            let need_reboot = st
                .install_report
                .as_ref()
                .map(|r| r.reboot_required)
                .unwrap_or(st.uninstall_reboot);
            if need_reboot && st.error_text.is_none() {
                st.should_reboot_on_exit = true;
            }
            return true;
        }
        HitId::BtnDoneClose => {
            return true;
        }
        HitId::DotTrack | HitId::ShowcaseArea | HitId::DisabledClose | HitId::None => return false,
    }
    InvalidateRect(hwnd, std::ptr::null(), 0);
    false
}

unsafe fn start_install_worker(hwnd: HWND, st: &mut AppState) {
    let start_ms = win32::tick_count();
    st.trigger_stage_morph(0, 1, start_ms);
    st.screen = Screen::Installing;
    st.progress = 2;
    st.status_text = tr("Подготовка установки...", "Preparing installation...").to_string();
    st.error_text = None;
    st.install_report = None;
    st.slide_idx = 0;
    st.slide_visual_pos = 0.0;
    st.dots_dragging = false;
    st.crt_tab = 1;
    st.crt_stream.clear();
    st.crt_stream_epoch = st.crt_stream_epoch.wrapping_add(1);
    st.crt_char_phases.clear();
    st.crt_revealed_chars = 0;
    st.crt_wrap_cache_key = (usize::MAX, 0, 0, 0);
    st.crt_wrap_cache.clear();
    st.install_start_ms = Some(start_ms);
    st.install_end_ms = None;

    {
        let mut w = st.worker.lock().unwrap_or_else(|e| e.into_inner());
        w.percent = 2;
        w.status = st.status_text.clone();
        w.crt_lines.clear();
        w.install_res = None;
        w.uninstall_res = None;
    }

    let hwnd_val = hwnd as usize;
    let pkg_root = st.pkg_root.clone();
    let meta = st.meta.clone();
    let sys = st.sys.clone();
    let opts = st.opts.clone();
    let worker = Arc::clone(&st.worker);
    let alive = Arc::clone(&st.window_alive);

    std::thread::spawn(move || {
        let w_cb = Arc::clone(&worker);
        let w_crt = Arc::clone(&worker);
        let alive_cb = Arc::clone(&alive);
        let alive_crt = Arc::clone(&alive);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            installer::run_install(
                &pkg_root,
                &meta,
                &sys,
                &opts,
                move |pct, text| {
                    {
                        let mut g = w_cb.lock().unwrap_or_else(|e| e.into_inner());
                        g.percent = pct;
                        g.status = text.to_string();
                    }
                    if alive_cb.load(Ordering::Acquire) {
                        PostMessageW(hwnd_val as HWND, WM_APP_WORKER, 0, 0);
                    }
                },
                move |crt_msg| {
                    {
                        let mut g = w_crt.lock().unwrap_or_else(|e| e.into_inner());
                        g.crt_lines.push(crt_msg.to_string());
                    }
                    if alive_crt.load(Ordering::Acquire) {
                        PostMessageW(hwnd_val as HWND, WM_APP_WORKER, 0, 0);
                    }
                },
            )
        }))
        .unwrap_or_else(|_| Err(tr("Внутренний сбой (panic) потока установки.", "Internal panic inside install worker.").to_string()));
        {
            let mut g = worker.lock().unwrap_or_else(|e| e.into_inner());
            g.install_res = Some(res);
        }
        if alive.load(Ordering::Acquire) {
            PostMessageW(hwnd_val as HWND, WM_APP_WORKER, 0, 0);
        }
    });

    SetTimer(hwnd, TIMER_SLIDE, 9000, std::ptr::null());
    SetTimer(hwnd, TIMER_POLL, 150, std::ptr::null());
}

unsafe fn start_uninstall_worker(hwnd: HWND, st: &mut AppState) {
    let start_ms = win32::tick_count();
    st.trigger_stage_morph(3, 4, start_ms);
    st.screen = Screen::Uninstalling;
    st.progress = 5;
    st.status_text = tr("Подготовка удаления...", "Preparing uninstallation...").to_string();
    st.error_text = None;
    st.uninstall_succeeded = false;
    st.crt_tab = 1;
    st.crt_stream.clear();
    st.crt_stream_epoch = st.crt_stream_epoch.wrapping_add(1);
    st.crt_char_phases.clear();
    st.crt_revealed_chars = 0;
    st.crt_wrap_cache_key = (usize::MAX, 0, 0, 0);
    st.crt_wrap_cache.clear();
    st.install_start_ms = Some(start_ms);
    st.install_end_ms = None;

    {
        let mut w = st.worker.lock().unwrap_or_else(|e| e.into_inner());
        w.percent = 5;
        w.status = st.status_text.clone();
        w.crt_lines.clear();
        w.install_res = None;
        w.uninstall_res = None;
    }

    let hwnd_val = hwnd as usize;
    let worker = Arc::clone(&st.worker);
    let alive = Arc::clone(&st.window_alive);

    std::thread::spawn(move || {
        let w_cb = Arc::clone(&worker);
        let alive_cb = Arc::clone(&alive);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            uninstaller::run_uninstall(move |pct, text| {
                let elapsed_s = win32::tick_count().saturating_sub(start_ms) / 1000;
                {
                    let mut g = w_cb.lock().unwrap_or_else(|e| e.into_inner());
                    g.percent = pct;
                    g.status = text.to_string();
                    g.crt_lines.push(format!("{:02}:{:02} {}", elapsed_s / 60, elapsed_s % 60, text));
                }
                if alive_cb.load(Ordering::Acquire) {
                    PostMessageW(hwnd_val as HWND, WM_APP_WORKER, 0, 0);
                }
            })
        }))
        .unwrap_or_else(|_| Err(tr("Внутренний сбой (panic) потока удаления.", "Internal panic inside uninstall worker.").to_string()));
        {
            let mut g = worker.lock().unwrap_or_else(|e| e.into_inner());
            g.uninstall_res = Some(res);
        }
        if alive.load(Ordering::Acquire) {
            PostMessageW(hwnd_val as HWND, WM_APP_WORKER, 0, 0);
        }
    });

    SetTimer(hwnd, TIMER_POLL, 150, std::ptr::null());
}

unsafe fn poll_worker(hwnd: HWND, state_ptr: *mut AppState) {
    let (pct, status, new_crt, inst_done, uninst_done) = {
        let st = &*state_ptr;
        let mut g = st.worker.lock().unwrap_or_else(|e| e.into_inner());
        let drained = std::mem::take(&mut g.crt_lines);
        (g.percent, g.status.clone(), drained, g.install_res.take(), g.uninstall_res.take())
    };
    let mut changed;
    let mut need_release = false;
    {
        let st = &mut *state_ptr;
        changed = pct != st.progress || status != st.status_text || !new_crt.is_empty();
        st.progress = pct;
        st.status_text = status;
        if !new_crt.is_empty() {
            let phase = st.current_crt_phase();
            st.push_crt_tokens(&new_crt, phase);
        }

        if let Some(res) = inst_done {
            KillTimer(hwnd, TIMER_SLIDE);
            KillTimer(hwnd, TIMER_POLL);
            if st.dots_dragging || st.swipe_active {
                st.dots_dragging = false;
                st.dots_hover_idx = None;
                st.swipe_active = false;
                st.swipe_dx = 0.0;
                st.swipe_dy = 0.0;
                st.swipe_switched = false;
                need_release = true;
            }
            let done_ms = win32::tick_count();
            st.install_end_ms = Some(done_ms);
            match res {
                Ok(rep) => st.install_report = Some(rep),
                Err(e) => st.error_text = Some(e),
            }
            st.trigger_stage_morph(1, if st.error_text.is_some() { 5 } else { 2 }, done_ms);
            st.screen = Screen::Done;
            changed = true;
        }
        if let Some(res) = uninst_done {
            KillTimer(hwnd, TIMER_POLL);
            let done_ms = win32::tick_count();
            st.install_end_ms = Some(done_ms);
            match res {
                Ok(reboot) => {
                    st.uninstall_reboot = reboot;
                    st.uninstall_succeeded = true;
                }
                Err(e) => {
                    st.error_text = Some(e);
                    st.uninstall_succeeded = false;
                }
            }
            st.trigger_stage_morph(4, if st.error_text.is_some() { 5 } else { 2 }, done_ms);
            st.screen = Screen::UninstallDone;
            changed = true;
        }
    }
    if need_release {
        ReleaseCapture();
    }
    if changed {
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}


fn format_elapsed(st: &AppState) -> String {
    let Some(start) = st.install_start_ms else {
        return "00:00".to_string();
    };
    let end = st.install_end_ms.unwrap_or_else(win32::tick_count);
    let secs = end.saturating_sub(start) / 1000;
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

unsafe fn paint_window(hwnd: HWND, hdc_screen: HDC, st: &mut AppState) {
    let mut cr = RECT::default();
    GetClientRect(hwnd, &mut cr);
    let cw = cr.w().max(1);
    let ch = cr.h().max(1);

    let mem = CreateCompatibleDC(hdc_screen);
    if mem.is_null() {
        return;
    }
    if st.backbuf_bmp.is_null() || st.backbuf_w != cw || st.backbuf_h != ch {
        if !st.backbuf_bmp.is_null() {
            DeleteObject(st.backbuf_bmp as HGDIOBJ);
            st.backbuf_bmp = std::ptr::null_mut();
            st.backbuf_w = 0;
            st.backbuf_h = 0;
        }
        let fresh = CreateCompatibleBitmap(hdc_screen, cw, ch);
        if fresh.is_null() {
            DeleteDC(mem);
            return;
        }
        st.backbuf_bmp = fresh;
        st.backbuf_w = cw;
        st.backbuf_h = ch;
    }
    let old_bmp = SelectObject(mem, st.backbuf_bmp as HGDIOBJ);
    SetBkMode(mem, TRANSPARENT);

    st.hits.clear();
    fill_rect(mem, cr, COL_BG);

    let sb_w = st.s(284);
    let sb_h = ch.max(st.s(420));
    paint_header(mem, st, sb_w, cw);
    paint_sidebar(mem, st, sb_w, sb_h);
    paint_content(mem, st, sb_w, cw, ch);
    draw_square_border(mem, cr, COL_OUTER_BORDER);

    BitBlt(hdc_screen, 0, 0, cw, ch, mem, 0, 0, 0x00CC_0020 /* SRCCOPY */);
    st.last_paint_ms = win32::tick_count();
    SelectObject(mem, old_bmp);
    DeleteDC(mem);
}

unsafe fn paint_header(hdc: HDC, st: &mut AppState, sb_w: i32, cw: i32) {
    let f_brand = make_font(st, 15, FW_BOLD, false);
    let f_ver = make_font(st, 12, FW_BOLD, false);
    let f_btn = make_font(st, 12, FW_BOLD, false);

    // Centered over creeper head column (0 .. sb_w): "open" white + "frankendriver" green + [ver]
    let w_open = text_width(hdc, f_brand, "open");
    let w_fran = text_width(hdc, f_brand, "frankendriver");
    let ver_str = &st.meta.driver_version;
    let w_ver_txt = text_width(hdc, f_ver, ver_str);
    let ver_box_w = w_ver_txt + st.s(14);
    let total_w = w_open + w_fran + st.s(10) + ver_box_w;
    let bx = ((sb_w - total_w) / 2).max(st.s(10));
    let by = st.s(9);

    draw_text(hdc, "open", RECT { left: bx, top: by, right: bx + w_open + 2, bottom: st.s(30) }, f_brand, COL_TEXT, DT_LEFT | DT_SINGLELINE);
    draw_text(hdc, "frankendriver", RECT { left: bx + w_open, top: by, right: bx + w_open + w_fran + 2, bottom: st.s(30) }, f_brand, COL_GREEN, DT_LEFT | DT_SINGLELINE);

    let vx = bx + w_open + w_fran + st.s(10);
    let v_rc = RECT { left: vx, top: st.s(9), right: vx + ver_box_w, bottom: st.s(29) };
    draw_square_box(hdc, v_rc, rgb(24, 30, 22), rgb(66, 104, 24));
    draw_text(hdc, ver_str, v_rc, f_ver, COL_GREEN, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

    // Right flush window controls: [Copy log] [—] [×]
    let hdr_h = st.s(35);
    let lock_close = matches!(st.screen, Screen::Installing | Screen::Uninstalling);
    let close_rc = RECT { left: cw - st.s(41), top: 1, right: cw - 1, bottom: hdr_h };
    let close_bg = if lock_close {
        rgb(76, 36, 40)
    } else if st.hover == HitId::BtnWinClose {
        COL_RED_HOVER
    } else {
        COL_RED
    };
    fill_rect(hdc, close_rc, close_bg);
    {
        let pen = CreatePen(PS_SOLID, st.s(2).max(1), if lock_close { COL_MUTED } else { COL_TEXT });
        let op = SelectObject(hdc, pen as HGDIOBJ);
        let mx = (close_rc.left + close_rc.right) / 2;
        let my = (close_rc.top + close_rc.bottom) / 2;
        let d = st.s(5);
        MoveToEx(hdc, mx - d, my - d, std::ptr::null_mut());
        LineTo(hdc, mx + d + 1, my + d + 1);
        MoveToEx(hdc, mx + d, my - d, std::ptr::null_mut());
        LineTo(hdc, mx - d - 1, my + d + 1);
        SelectObject(hdc, op);
        DeleteObject(pen as HGDIOBJ);
    }
    st.hits.push(HitRect {
        id: if lock_close { HitId::DisabledClose } else { HitId::BtnWinClose },
        rect: close_rc,
    });

    let min_rc = RECT { left: close_rc.left - st.s(40), top: 1, right: close_rc.left, bottom: hdr_h };
    fill_rect(hdc, min_rc, if st.hover == HitId::BtnWinMin { COL_CARD_HOVER } else { COL_CARD });
    {
        let mx = (min_rc.left + min_rc.right) / 2;
        let my = (min_rc.top + min_rc.bottom) / 2;
        fill_rect(hdc, RECT { left: mx - st.s(5), top: my, right: mx + st.s(6), bottom: my + st.s(2).max(2) }, COL_TEXT);
    }
    st.hits.push(HitRect { id: HitId::BtnWinMin, rect: min_rc });

    // Variant 01 · Classic NVIDIA Green #76B900 GitHub Octocat icon button (left of Minimize)
    let gh_rc = RECT { left: min_rc.left - st.s(40), top: 1, right: min_rc.left, bottom: hdr_h };
    let gh_hovered = st.hover == HitId::BtnGitHub;
    let gh_bg = if gh_hovered { COL_CARD_HOVER } else { COL_CARD };
    fill_rect(hdc, gh_rc, gh_bg);
    draw_github_icon(hdc, st, gh_rc, gh_hovered, gh_bg);
    st.hits.push(HitRect { id: HitId::BtnGitHub, rect: gh_rc });

    let copy_lbl = tr("Копировать лог", "Copy log");
    let copied_lbl = tr("✓ Скопирован!", "✓ Copied!");
    let copy_w = (text_width(hdc, f_btn, copy_lbl) + st.s(42))
        .max(text_width(hdc, f_btn, copied_lbl) + st.s(20))
        .max(st.s(102));
    let copy_rc = RECT { left: gh_rc.left - copy_w, top: 1, right: gh_rc.left, bottom: hdr_h };
    let is_copied = win32::tick_count() < st.copied_until_ms;
    let copy_bg = if is_copied {
        COL_GREEN
    } else if st.hover == HitId::BtnCopyLog {
        COL_CARD_HOVER
    } else {
        COL_CARD
    };
    fill_rect(hdc, copy_rc, copy_bg);
    if is_copied {
        draw_text(hdc, copied_lbl, copy_rc, f_btn, COL_DARK_TXT, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    } else {
        let icon_rc = RECT {
            left: copy_rc.left + st.s(14),
            top: copy_rc.top + st.s(12),
            right: copy_rc.left + st.s(23),
            bottom: copy_rc.top + st.s(24),
        };
        draw_square_box(hdc, icon_rc, rgb(42, 54, 36), COL_GREEN);
        fill_rect(hdc, RECT { left: icon_rc.left + st.s(2), top: icon_rc.top - st.s(2), right: icon_rc.right - st.s(2), bottom: icon_rc.top + 1 }, COL_GREEN);
        draw_text(
            hdc,
            copy_lbl,
            RECT { left: icon_rc.right + st.s(6), top: copy_rc.top, right: copy_rc.right - st.s(6), bottom: copy_rc.bottom },
            f_btn,
            COL_TEXT,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE,
        );
    }
    st.hits.push(HitRect { id: HitId::BtnCopyLog, rect: copy_rc });
}

