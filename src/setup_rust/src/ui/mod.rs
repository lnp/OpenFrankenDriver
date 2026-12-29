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

pub struct OfbBackgroundUnpack {
    pub shared: Arc<crate::ofb_archive::UnpackShared>,
    pub join: Option<std::thread::JoinHandle<Result<(), String>>>,
}

pub(super) fn uninst_crt_token(pct: u32) -> &'static str {
    if pct <= 15 {
        "UNINST:STOP_SVC"
    } else if pct <= 30 {
        "UNINST:PNPUTIL"
    } else if pct <= 58 {
        "UNINST:NVCPL"
    } else if pct <= 75 {
        "UNINST:PHYSX"
    } else if pct < 100 {
        "UNINST:CLEANUP"
    } else {
        "UNINST:DONE"
    }
}

pub fn run_gui(
    pkg_root: PathBuf,
    meta: PackageMeta,
    sys: SystemSummary,
    avail: ComponentAvailability,
    slides: Vec<SlideItem>,
    start_uninstall: bool,
    initial_opts: InstallOptions,
    report_path: Option<&std::path::Path>,
    mut ofb_unpack: Option<OfbBackgroundUnpack>,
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

        let has_bg_unpack = !start_uninstall && ofb_unpack.is_some();
        let (init_all_done, init_pct, init_done_b, init_tot_b, init_elapsed) =
            if let Some(ref u) = ofb_unpack {
                if has_bg_unpack {
                    let s = &u.shared;
                    let all = s.all_done.load(Ordering::Acquire);
                    (
                        all,
                        if all { 100 } else { s.progress_pct() },
                        s.bytes_done.load(Ordering::Relaxed),
                        s.active_total_bytes(),
                        s.total_ms.load(Ordering::Relaxed),
                    )
                } else {
                    (false, 0, 0, 0, 0)
                }
            } else {
                (false, 0, 0, 0, 0)
            };
        let init_unpack_active = has_bg_unpack && !init_all_done;
        let init_word_idx = if start_uninstall {
            3
        } else if init_unpack_active {
            6
        } else {
            0
        };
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
            backbuf: ofd_core::gdi_shared::BackBuffer::default(),
            last_paint_cw_ch: (0, 0),
            fonts: FontCache::default(),
            dots_first_cx: 0.0,
            dots_step_x: 0.0,
            dots_dragging: false,
            dots_hover_idx: None,
            screen: initial_screen,
            dpi: 96,
            last_work_w: 0,
            last_work_h: 0,
            user_moved: false,
            drag_start_pos: None,
            hover: HitId::None,
            hits: Vec::new(),
            progress: 0,
            status_text: String::new(),
            install_report: None,
            error_text: None,
            uninstall_reboot: false,
            uninstall_succeeded: false,
            worker,
            unpack_shared: ofb_unpack.as_ref().map(|u| Arc::clone(&u.shared)),
            had_overlay_unpack: has_bg_unpack,
            unpack_active: init_unpack_active,
            unpack_all_done: init_all_done,
            unpack_pct: init_pct,
            unpack_done_bytes: init_done_b,
            unpack_total_bytes: init_tot_b,
            unpack_elapsed_ms: init_elapsed,
            unpack_error: None,
            unpack_crt_stage: 0,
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
            slide_txt_cache: ((usize::MAX, 0, 0, false), 15, 0, 0),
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
        let install_report = state_back.install_report.clone();
        let error_text = state_back.error_text.clone().or_else(|| state_back.unpack_error.clone());
        let driver_ver = state_back.meta.driver_version.clone();
        let finished_ok = uninstall_ok || install_report.is_some();
        let had_error = error_text.is_some();
        let cancelled = !finished_ok && !had_error;
        drop(state_back);
        GdiplusShutdown(gp_token);

        if uninstall_ok {
            uninstaller::schedule_self_cleanup_if_installed(reboot);
        }
        let has_self_ofb = ofb_unpack.is_some();
        if let Some(mut u) = ofb_unpack.take() {
            u.shared.cancel.store(true, Ordering::Release);
            if let Some(jh) = u.join.take() {
                let _ = jh.join();
            }
            crate::ofb_archive::cleanup_partial_unpack_dir(&pkg_root);
        }
        if !has_self_ofb {
            installer::schedule_temp_unpack_cleanup_if_sfx(&pkg_root, reboot);
        }
        let code = if had_error || cancelled { 1 } else { 0 };
        if let Some(rp) = report_path {
            let mode = if cancelled {
                if start_uninstall { "gui-uninstall-cancelled" } else { "gui-install-cancelled" }
            } else if start_uninstall {
                "gui-uninstall"
            } else {
                "gui-install"
            };
            let errs: Vec<String> = error_text.into_iter().collect();
            let mut details: Vec<(&str, String)> = Vec::new();
            details.push(("reboot_requested", reboot.to_string()));
            details.push(("log_path", win32::log_file_path().display().to_string()));
            if let Some(ref rep) = install_report {
                details.push(("reboot_required", rep.reboot_required.to_string()));
                details.push(("installed_components", rep.installed_components.join("; ")));
            }
            ofd_core::cli::write_json_report(Some(rp), mode, finished_ok && !had_error, code, &driver_ver, &details, &errs);
        }
        if reboot {
            if let Err(err_detail) = win32::reboot_system_now_detailed() {
                win32::log_line(&format!("WARNING: automatic system reboot failed ({err_detail})."));
                win32::show_error_box(
                    "openfrankendriver",
                    tr(
                        "Не удалось инициировать перезагрузку автоматически. Пожалуйста, перезагрузите компьютер вручную.",
                        "Could not trigger automatic system reboot. Please restart your computer manually.",
                    ),
                );
            }
        }
        code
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
    if let Some(ref mut caught) = st.cat.caught {
        caught.vx *= ratio;
        caught.vy *= ratio;
        for nx in &mut caught.nodes_x {
            *nx *= ratio;
        }
        for ny in &mut caught.nodes_y {
            *ny *= ratio;
        }
    }
    for h in &mut st.cat.hearts {
        h.x *= ratio;
        h.y *= ratio;
        h.vx *= ratio;
        h.vy *= ratio;
    }
}

pub(super) fn compute_window_pos(
    work_rc: RECT,
    ww: i32,
    wh: i32,
    cur_wr: Option<RECT>,
    force_center: bool,
    user_moved: bool,
) -> (i32, i32) {
    if !force_center && user_moved {
        if let Some(wr) = cur_wr {
            let max_x = (work_rc.right - ww).max(work_rc.left);
            let max_y = (work_rc.bottom - wh).max(work_rc.top);
            return (wr.left.clamp(work_rc.left, max_x), wr.top.clamp(work_rc.top, max_y));
        }
    }
    (
        work_rc.left + ((work_rc.w() - ww) / 2).max(0),
        work_rc.top + ((work_rc.h() - wh) / 2).max(0),
    )
}

fn should_skip_mid_install_display_bounce(
    force_center: bool,
    user_moved: bool,
    screen: Screen,
    raw_dpi_hint: i32,
) -> bool {
    !force_center
        && user_moved
        && matches!(screen, Screen::Installing | Screen::Uninstalling)
        && raw_dpi_hint == 0
}

unsafe fn recenter_and_fit_window(hwnd: HWND, state_ptr: *mut AppState, raw_dpi_hint: i32, force_center: bool) {
    let work_rc = get_monitor_work_area(hwnd);
    let raw_dpi = if raw_dpi_hint > 0 {
        raw_dpi_hint
    } else {
        ofd_core::gdi_shared::get_dpi_for_window(hwnd)
    };
    let next_dpi = clamp_dpi_to_work(raw_dpi, work_rc);
    let mut cur_wr = RECT::default();
    let has_wr = GetWindowRect(hwnd, &mut cur_wr) != 0;
    let pos_update = {
        let st = &mut *state_ptr;
        // Skip temporary MSBDA display-bounce resizes mid-install ONLY when the user manually positioned the window,
        // so default-centered windows recenter immediately as soon as the new driver restores native resolution.
        if should_skip_mid_install_display_bounce(force_center, st.user_moved, st.screen, raw_dpi_hint) {
            None
        } else {
            let work_changed = work_rc.w() != st.last_work_w || work_rc.h() != st.last_work_h;
            let prev_dpi = st.dpi;
            let dpi_changed = next_dpi != prev_dpi;
            st.dpi = next_dpi;
            rescale_cat_for_dpi(st, prev_dpi, next_dpi);
            st.last_work_w = work_rc.w();
            st.last_work_h = work_rc.h();
            let ww = st.s(900).min(work_rc.w().max(320));
            let wh = st.s(580).min(work_rc.h().max(240));
            if !st.cat.rain_init {
                let dg = DeskGeometry::for_sidebar(st.s(284), wh.max(st.s(420)), st.dpi, st.s(22), st.s(10));
                st.cat.x = dg.sleep_x;
                st.cat.y = dg.sleep_y;
                st.cat.hop_from_x = dg.sleep_x;
                st.cat.hop_from_y = dg.sleep_y;
            }
            let (wx, wy) = compute_window_pos(
                work_rc,
                ww,
                wh,
                has_wr.then_some(cur_wr),
                force_center,
                st.user_moved,
            );
            // Recenter automatically when `!user_moved` even if the OS shifted/clamped cur_wr during low-res MSBDA
            // and work_rc looks unchanged back on native resolution.
            let drifted = has_wr && (wx != cur_wr.left || wy != cur_wr.top || ww != cur_wr.w() || wh != cur_wr.h());
            if force_center || work_changed || dpi_changed || (!st.user_moved && drifted) {
                if has_wr && wx == cur_wr.left && wy == cur_wr.top && ww == cur_wr.w() && wh == cur_wr.h() {
                    None
                } else {
                    Some((wx, wy, ww, wh))
                }
            } else {
                None
            }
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

unsafe fn invalidate_anim_tick(hwnd: HWND, st: &mut AppState) {
    if matches!(st.screen, Screen::Installing) {
        InvalidateRect(hwnd, std::ptr::null(), 0);
        return;
    }
    let mut cr = RECT::default();
    if GetClientRect(hwnd, &mut cr) == 0 {
        InvalidateRect(hwnd, std::ptr::null(), 0);
        return;
    }
    let hdr_h = st.s(36);
    let sb_w = st.s(284);
    let sb_rc = RECT { left: 0, top: hdr_h, right: sb_w, bottom: cr.bottom };
    InvalidateRect(hwnd, &sb_rc, 0);
    if st.copied_until_ms > 0 && win32::tick_count() >= st.copied_until_ms {
        st.copied_until_ms = 0;
        let hdr_rc = RECT { left: 0, top: 0, right: cr.right, bottom: hdr_h };
        InvalidateRect(hwnd, &hdr_rc, 0);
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
            if new_dpi > 0 {
                let suggested = &*(lparam as *const RECT);
                let work_rc = ofd_core::gdi_shared::get_monitor_work_area_for_rect(hwnd, suggested);
                let eff_dpi = clamp_dpi_to_work(new_dpi, work_rc);
                let (wx, wy, ww, wh) = {
                    let st = &mut *state_ptr;
                    let prev_dpi = st.dpi;
                    st.dpi = eff_dpi;
                    rescale_cat_for_dpi(st, prev_dpi, eff_dpi);
                    st.last_work_w = work_rc.w();
                    st.last_work_h = work_rc.h();
                    let ww = st.s(900).min(work_rc.w().max(320));
                    let wh = st.s(580).min(work_rc.h().max(240));
                    let (wx, wy) = if st.drag_start_pos.is_some() {
                        (suggested.left, suggested.top)
                    } else {
                        compute_window_pos(work_rc, ww, wh, Some(*suggested), false, st.user_moved)
                    };
                    (wx, wy, ww, wh)
                };
                SetWindowPos(hwnd, std::ptr::null_mut(), wx, wy, ww, wh, 0x0014);
                InvalidateRect(hwnd, std::ptr::null(), 0);
            }
            0
        }
        WM_ENTERSIZEMOVE => {
            let mut wr = RECT::default();
            if GetWindowRect(hwnd, &mut wr) != 0 {
                (&mut *state_ptr).drag_start_pos = Some((wr.left, wr.top));
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_EXITSIZEMOVE => {
            let mut wr = RECT::default();
            let st = &mut *state_ptr;
            if let Some((sx, sy)) = st.drag_start_pos.take() {
                if GetWindowRect(hwnd, &mut wr) != 0 && (wr.left != sx || wr.top != sy) {
                    st.user_moved = true;
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DISPLAYCHANGE => {
            let st = &mut *state_ptr;
            st.backbuf.clear();
            st.last_paint_cw_ch = (0, 0);
            recenter_and_fit_window(hwnd, state_ptr, 0, false);
            0
        }
        WM_SETTINGCHANGE => {
            if !ofd_core::gdi_shared::is_wm_settingchange_env(wparam, lparam) {
                recenter_and_fit_window(hwnd, state_ptr, 0, false);
            }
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
                    invalidate_showcase_only(hwnd, st);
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
                    let now_ms = win32::tick_count();
                    if now_ms > st.last_jelly_ms {
                        let dt = (now_ms - st.last_jelly_ms) as f64 * 0.001;
                        st.last_jelly_ms = now_ms;
                        st.tick_showcase_jelly(dt);
                    }
                    invalidate_showcase_only(hwnd, st);
                    (true, now_ms.saturating_sub(st.last_paint_ms) >= 14)
                } else {
                    let hit = hit_test(&st.hits, x, y);
                    let hover_dot = if hit == HitId::DotTrack && !st.slides.is_empty() {
                        Some(st.dot_index_for_x(x))
                    } else {
                        None
                    };
                    if hit != st.hover || hover_dot != st.dots_hover_idx {
                        let prev = st.hover;
                        st.hover = hit;
                        st.dots_hover_idx = hover_dot;
                        if matches!(prev, HitId::None | HitId::ShowcaseArea | HitId::DotTrack)
                            && matches!(hit, HitId::None | HitId::ShowcaseArea | HitId::DotTrack)
                        {
                            invalidate_showcase_only(hwnd, st);
                        } else {
                            InvalidateRect(hwnd, std::ptr::null(), 0);
                        }
                    }
                    (!matches!(hit, HitId::None), false)
                }
            };
            if need_update {
                UpdateWindow(hwnd);
            } else if handled {
                ofd_core::gdi_shared::track_mouse_leave(hwnd);
            }
            0
        }
        0x02A3 /* WM_MOUSELEAVE */ | 0x00A0 /* WM_NCMOUSEMOVE */ => {
            let st = &mut *state_ptr;
            if !st.dots_dragging && !st.swipe_active && (!matches!(st.hover, HitId::None) || st.dots_hover_idx.is_some()) {
                st.hover = HitId::None;
                st.dots_hover_idx = None;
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
            enum ClickAct { None, Capture, Minimize, Destroy, CopyLogError, InstallConfirm }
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
                        poke_cat(st);
                        InvalidateRect(hwnd, std::ptr::null(), 0);
                    }
                    ClickAct::None
                } else if hit == HitId::BtnWinMin {
                    ClickAct::Minimize
                } else if hit == HitId::BtnInstall {
                    ClickAct::InstallConfirm
                } else if hit == HitId::BtnCopyLog {
                    let live_txt = win32::get_live_log_text();
                    if win32::set_clipboard_unicode(hwnd, &live_txt) {
                        st.copied_until_ms = win32::tick_count().saturating_add(2000);
                        ClickAct::None
                    } else {
                        ClickAct::CopyLogError
                    }
                } else if handle_click(hwnd, st, hit) {
                    ClickAct::Destroy
                } else {
                    ClickAct::None
                }
            };
            match act {
                ClickAct::Capture => { SetCapture(hwnd); }
                ClickAct::Minimize => { ShowWindow(hwnd, SW_MINIMIZE); }
                ClickAct::Destroy => { DestroyWindow(hwnd); }
                ClickAct::InstallConfirm => { trigger_install_with_confirm(hwnd, state_ptr); }
                ClickAct::CopyLogError => {
                    // Display modal MessageBoxW outside `&mut AppState` borrow so nested WM_PAINT/WM_TIMER cannot alias it.
                    win32::show_error_box_owned(
                        hwnd,
                        "openfrankendriver",
                        tr("Не удалось скопировать лог в буфер обмена.", "Failed to copy log to clipboard."),
                    );
                }
                ClickAct::None => {}
            }
            0
        }
        WM_LBUTTONUP => {
            let x = (lparam as i16) as i32;
            let (was_dots, was_swipe) = {
                let st = &mut *state_ptr;
                let d = st.dots_dragging;
                let s = st.swipe_active;
                if d {
                    st.dots_dragging = false;
                }
                if s {
                    if !st.swipe_switched && !st.slides.is_empty() {
                        let edge_pad = st.s(20);
                        let n = st.slides.len();
                        if st.swipe_max_dist < 6.0
                            || (x <= st.showcase_rc.left + edge_pad && st.swipe_dx < -8.0)
                            || st.swipe_dx <= -55.0
                        {
                            let next = (st.slide_idx + 1) % n;
                            st.switch_slide_dir(hwnd, next, true);
                        } else if (x >= st.showcase_rc.right - edge_pad && st.swipe_dx > 8.0)
                            || st.swipe_dx >= 55.0
                        {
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
                invalidate_showcase_only(hwnd, st);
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
            let mut install_confirm = false;
            {
                let st = &mut *state_ptr;
                if st.screen == Screen::Installing && !st.slides.is_empty() {
                    let n = st.slides.len();
                    if wparam == VK_LEFT {
                        let prev = if st.slide_idx == 0 { n - 1 } else { st.slide_idx - 1 };
                        st.switch_slide_dir(hwnd, prev, false);
                        invalidate_showcase_only(hwnd, st);
                    } else if wparam == VK_RIGHT {
                        let next = (st.slide_idx + 1) % n;
                        st.switch_slide_dir(hwnd, next, true);
                        invalidate_showcase_only(hwnd, st);
                    }
                } else if wparam == VK_ESCAPE && matches!(st.screen, Screen::Components | Screen::Done | Screen::UninstallConfirm | Screen::UninstallDone) {
                    should_destroy = true;
                } else if wparam == VK_RETURN {
                    match st.screen {
                        Screen::Components => {
                            if st.unpack_error.is_none() {
                                install_confirm = true;
                            }
                        }
                        Screen::UninstallConfirm => { should_destroy = handle_click(hwnd, st, HitId::BtnUninstallConfirm); }
                        Screen::Done => {
                            let needs_reboot = st.install_report.as_ref().map(|r| r.reboot_required).unwrap_or(false);
                            let hit = if st.error_text.is_some() || needs_reboot {
                                HitId::BtnDoneClose
                            } else {
                                HitId::BtnDonePrimary
                            };
                            should_destroy = handle_click(hwnd, st, hit);
                        }
                        Screen::UninstallDone => {
                            should_destroy = handle_click(hwnd, st, HitId::BtnDoneClose);
                        }
                        Screen::Installing | Screen::Uninstalling => {}
                    }
                }
            }
            if should_destroy {
                DestroyWindow(hwnd);
            } else if install_confirm {
                trigger_install_with_confirm(hwnd, state_ptr);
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
                    invalidate_showcase_only(hwnd, st);
                }
            } else if wparam == TIMER_CRT {
                st.crt_blink_on = !st.crt_blink_on;
                if IsIconic(hwnd) == 0 {
                    invalidate_anim_tick(hwnd, st);
                }
            } else if wparam == TIMER_ANIM {
                if IsIconic(hwnd) != 0 {
                    return 0;
                }
                st.advance_crt_typewriter();
                st.tick_slide_pill();
                let now_ms = win32::tick_count();
                st.poll_unpack_state(now_ms);
                let dt = if st.last_jelly_ms == 0 || now_ms <= st.last_jelly_ms {
                    0.033
                } else {
                    (now_ms - st.last_jelly_ms) as f64 * 0.001
                };
                st.last_jelly_ms = now_ms;
                st.tick_showcase_jelly(dt);
                tick_cat_and_matrix(hwnd, st);
                invalidate_anim_tick(hwnd, st);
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
            st.backbuf.clear();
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
                paint_window(hwnd, hdc, &ps.rcPaint, st);
            }
            EndPaint(hwnd, &ps);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

#[inline]
unsafe fn invalidate_showcase_only(hwnd: HWND, st: &AppState) {
    let ptr = if st.showcase_rc.w() > 0 && st.showcase_rc.h() > 0 {
        &st.showcase_rc as *const RECT
    } else {
        std::ptr::null()
    };
    InvalidateRect(hwnd, ptr, 0);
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
            // Handled outside `&mut AppState` in WM_LBUTTONDOWN.
            return false;
        }
        HitId::BtnGitHub => {
            win32::open_url_external("https://github.com/lnp/OpenFrankenDriver");
            return false;
        }
        HitId::BtnBoosty => {
            win32::open_url_external("https://boosty.to/defrag");
            return false;
        }
        HitId::BtnWinMin => {
            // Handled outside `&mut AppState` in WM_LBUTTONDOWN to avoid re-entrant aliasing on ShowWindow.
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
            if st.avail.vcpp && !(st.sys.vc_x64_ok && st.sys.vc_x86_ok) {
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
        HitId::ChkEacCompat => {
            if st.avail.eac_compat {
                st.opts.eac_compat = !st.opts.eac_compat;
            }
        }
        HitId::BtnCancel | HitId::BtnUninstallBack => {
            return true;
        }
        HitId::BtnInstall => {
            // Handled outside `&mut AppState` in WM_LBUTTONDOWN / WM_KEYDOWN so confirmation dialog cannot alias state.
            return false;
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

pub(super) fn foreign_clean_warning_message(sys: &SystemSummary) -> Option<String> {
    if !sys.has_foreign_nvidia() {
        return None;
    }
    let header = match sys.current_driver_version.as_deref() {
        Some(ver) => format!(
            "{} ({ver}).",
            tr(
                "В системе обнаружен сторонний драйвер NVIDIA",
                "A third-party NVIDIA driver is currently installed on this system",
            )
        ),
        None => tr(
            "В системе обнаружены компоненты официального драйвера или NVIDIA App.",
            "Official NVIDIA driver or NVIDIA App components were detected on this system.",
        )
        .to_string(),
    };
    Some(format!(
        "{header}\r\n\r\n{}\r\n\r\n{}",
        tr(
            "Установка поверх них без «Чистой установки» может оставить активные службы (NVIDIA App, NvContainer, телеметрия) и вызвать конфликты или сбои.",
            "Installing over them without Clean Install may leave active background services (NVIDIA App, NvContainer, telemetry) and cause conflicts or instability.",
        ),
        tr(
            "Вы действительно хотите продолжить БЕЗ чистой установки?",
            "Do you really want to continue WITHOUT Clean Install?",
        )
    ))
}

unsafe fn trigger_install_with_confirm(hwnd: HWND, state_ptr: *mut AppState) {
    let warn_opt = {
        let st = &*state_ptr;
        if st.unpack_error.is_some() {
            return;
        }
        if st.opts.clean_install {
            None
        } else {
            foreign_clean_warning_message(&st.sys)
        }
    };
    if let Some(msg) = warn_opt {
        let proceed = win32::confirm_yesno_warning_box(
            hwnd,
            tr("Внимание — обнаружен сторонний драйвер", "Warning — Third-Party Driver Detected"),
            &msg,
        );
        if !proceed {
            return;
        }
    }
    let st = &mut *state_ptr;
    if st.screen == Screen::Components {
        start_install_worker(hwnd, st);
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}

unsafe fn start_install_worker(hwnd: HWND, st: &mut AppState) {
    let start_ms = win32::tick_count();
    if st.slides.is_empty() {
        let seed = start_ms ^ (std::process::id() as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
        st.slides = crate::slides::load_from_package(seed);
    }
    let core_ready = st
        .unpack_shared
        .as_ref()
        .is_some_and(|u| u.core_done.load(Ordering::Acquire));
    if st.unpack_active && !core_ready {
        // Stay on stage 6 ("РАСПАКОВКА" / "UNPACKING") until Core group finishes.
    } else if st.unpack_active {
        st.unpack_active = false;
        st.trigger_stage_morph(6, 1, start_ms);
    } else {
        st.trigger_stage_morph(0, 1, start_ms);
    }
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
    st.unpack_crt_stage = 0;
    st.poll_unpack_state(start_ms);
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
    let unpack_shared = st.unpack_shared.clone();
    let alive = Arc::clone(&st.window_alive);

    std::thread::spawn(move || {
        let w_cb = Arc::clone(&worker);
        let w_crt = Arc::clone(&worker);
        let alive_cb = Arc::clone(&alive);
        let alive_crt = Arc::clone(&alive);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            installer::run_install_with_unpack(
                &pkg_root,
                &meta,
                &sys,
                &opts,
                unpack_shared,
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
    let meta = st.meta.clone();
    let worker = Arc::clone(&st.worker);
    let alive = Arc::clone(&st.window_alive);

    std::thread::spawn(move || {
        let w_cb = Arc::clone(&worker);
        let alive_cb = Arc::clone(&alive);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let last_tok = std::cell::Cell::new("");
            uninstaller::run_uninstall_with_meta(&meta, move |pct, text| {
                let tok = uninst_crt_token(pct);
                {
                    let mut g = w_cb.lock().unwrap_or_else(|e| e.into_inner());
                    g.percent = pct;
                    g.status = text.to_string();
                    if last_tok.get() != tok {
                        last_tok.set(tok);
                        g.crt_lines.push(tok.to_string());
                    }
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
    let mut finished_screen = false;
    {
        let st = &mut *state_ptr;
        let now_ms = win32::tick_count();
        changed = st.poll_unpack_state(now_ms) || pct != st.progress || status != st.status_text || !new_crt.is_empty();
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
                Err(e) => {
                    win32::log_line(&format!("GUI INSTALL ERROR: {e}"));
                    st.error_text = Some(e);
                }
            }
            let from_word = if st.unpack_active {
                st.unpack_active = false;
                6
            } else {
                1
            };
            st.trigger_stage_morph(from_word, if st.error_text.is_some() { 5 } else { 2 }, done_ms);
            st.flush_crt_typewriter();
            st.screen = Screen::Done;
            changed = true;
            finished_screen = true;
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
                    win32::log_line(&format!("GUI UNINSTALL ERROR: {e}"));
                    st.error_text = Some(e);
                    st.uninstall_succeeded = false;
                }
            }
            st.trigger_stage_morph(4, if st.error_text.is_some() { 5 } else { 2 }, done_ms);
            st.flush_crt_typewriter();
            st.screen = Screen::UninstallDone;
            changed = true;
            finished_screen = true;
        }
    }
    if need_release {
        ReleaseCapture();
    }
    if finished_screen {
        // Refit & recenter once installation/uninstallation finishes in case resolution/DPI changed mid-install.
        recenter_and_fit_window(hwnd, state_ptr, 0, false);
    }
    if changed {
        InvalidateRect(hwnd, std::ptr::null(), 0);
    }
}


fn format_elapsed(st: &AppState) -> String {
    let Some(start) = st.install_start_ms else {
        return "CRT LOG".to_string();
    };
    let end = st.install_end_ms.unwrap_or_else(win32::tick_count);
    let secs = end.saturating_sub(start) / 1000;
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

unsafe fn paint_window(hwnd: HWND, hdc_screen: HDC, rc_paint: &RECT, st: &mut AppState) {
    let mut cr = RECT::default();
    GetClientRect(hwnd, &mut cr);
    let cw = cr.w().max(1);
    let ch = cr.h().max(1);

    let hdr_h = st.s(36);
    let sb_w = st.s(284);
    let sb_h = ch.max(st.s(420));
    let full = st.last_paint_cw_ch != (cw, ch)
        || (rc_paint.left <= 0 && rc_paint.top <= 0 && rc_paint.right >= cw && rc_paint.bottom >= ch);

    let mut backbuf = std::mem::take(&mut st.backbuf);
    let painted = backbuf.paint_frame(hdc_screen, cw, ch, |mem| {
        if full {
            st.hits.clear();
            fill_rect(mem, cr, COL_BG);
            paint_header(mem, st, sb_w, cw);
            paint_sidebar(mem, st, sb_w, sb_h);
            paint_content(mem, st, sb_w, cw, ch);
            draw_square_border(mem, cr, COL_OUTER_BORDER);
        } else {
            let clip_rc = RECT {
                left: rc_paint.left.max(0),
                top: rc_paint.top.max(0),
                right: rc_paint.right.min(cw),
                bottom: rc_paint.bottom.min(ch),
            };
            let saved = SaveDC(mem);
            IntersectClipRect(mem, clip_rc.left, clip_rc.top, clip_rc.right, clip_rc.bottom);
            fill_rect(mem, clip_rc, COL_BG);
            if clip_rc.top < hdr_h {
                st.hits.retain(|h| !matches!(h.id, HitId::BtnCopyLog | HitId::BtnGitHub | HitId::BtnWinMin | HitId::BtnWinClose | HitId::DisabledClose));
                paint_header(mem, st, sb_w, cw);
            }
            if clip_rc.left < sb_w && clip_rc.bottom > hdr_h {
                st.hits.retain(|h| !matches!(h.id, HitId::TabCrtSys | HitId::TabCrtLog | HitId::BtnBoosty));
                paint_sidebar(mem, st, sb_w, sb_h);
            }
            if clip_rc.right > sb_w && clip_rc.bottom > hdr_h {
                st.hits.retain(|h| matches!(h.id, HitId::BtnCopyLog | HitId::BtnGitHub | HitId::BtnWinMin | HitId::BtnWinClose | HitId::DisabledClose | HitId::TabCrtSys | HitId::TabCrtLog | HitId::BtnBoosty));
                paint_content(mem, st, sb_w, cw, ch);
            }
            if clip_rc.left <= 0 || clip_rc.top <= 0 || clip_rc.right >= cw || clip_rc.bottom >= ch {
                draw_square_border(mem, cr, COL_OUTER_BORDER);
            }
            RestoreDC(mem, saved);
        }
    });
    st.backbuf = backbuf;
    if painted {
        st.last_paint_cw_ch = (cw, ch);
        st.last_paint_ms = win32::tick_count();
    }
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
    ofd_core::gdi_shared::draw_close_x_glyph(
        hdc,
        close_rc,
        st.s(5),
        st.s(2).max(1),
        if lock_close { COL_MUTED } else { COL_TEXT },
    );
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

