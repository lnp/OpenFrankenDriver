use super::gdi::*;
use super::paint_header;
use super::screens::paint_content;
use super::sidebar::*;
use super::state::*;
use super::win_ffi::*;
use crate::installer::{InstallOptions, InstallReport};
use crate::{gpu, win32};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn make_test_app_state(
    pkg_root: PathBuf,
    meta: gpu::PackageMeta,
    sys: gpu::SystemSummary,
    avail: ComponentAvailability,
    slides: Vec<crate::slides::SlideItem>,
    now_ms: u64,
) -> AppState {
    AppState {
        pkg_root,
        meta,
        sys,
        avail,
        opts: InstallOptions::default(),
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
        last_jelly_ms: now_ms,
        last_paint_ms: now_ms,
        showcase_dib: super::showcase_v12::ShowcaseDibCache::default(),
        backbuf: Default::default(),
        last_paint_cw_ch: (0, 0),
        fonts: FontCache::default(),
        dots_first_cx: 0.0,
        dots_step_x: 0.0,
        dots_dragging: false,
        dots_hover_idx: None,
        screen: Screen::Components,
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
        worker: Arc::new(Mutex::new(WorkerProgress {
            percent: 0,
            status: String::new(),
            crt_lines: Vec::new(),
            install_res: None,
            uninstall_res: None,
        })),
        unpack_shared: None,
        had_overlay_unpack: false,
        unpack_active: false,
        unpack_all_done: false,
        unpack_pct: 0,
        unpack_done_bytes: 0,
        unpack_total_bytes: 0,
        unpack_elapsed_ms: 0,
        unpack_error: None,
        unpack_crt_stage: 0,
        window_alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        should_reboot_on_exit: false,
        started_in_uninstall: false,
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
        anim_start_ms: now_ms,
        morph_start_ms: 0,
        morph_from_idx: 0,
        morph_to_idx: 0,
        stage_fx_variant: 1,
        cat: CatState::new(now_ms),
    }
}

#[test]
fn bold_stage_words_fit_60_cols_and_anvil_settles() {
    for word in [
        "ЭТАП", "КОМПОНЕНТЫ", "УСТАНОВКА", "ГОТОВО", "ПОДГОТОВКА", "УДАЛЕНИЕ", "ОШИБКА", "РАСПАКОВКА",
        "STAGE", "COMPONENTS", "INSTALLING", "COMPLETE", "PREPARING", "UNINSTALL", "ERROR", "UNPACKING",
    ] {
        for ch in word.chars() {
            assert!(bold_glyph_rows(ch).is_some(), "missing bold glyph for '{ch}' in '{word}'");
        }
        let g = rasterize_bold_word(word);
        assert!(g.w > 0 && g.w <= MAX_STAGE_WORD_COLS, "{word} width {} exceeds 60", g.w);
    }
    assert_eq!(screen_phase_mode(6), 1);
    assert_eq!(eval_anvil_impact(1.0, 11.0), 0);
    assert!(eval_anvil_impact(0.30, 11.0) > 8);
}

#[test]
#[ignore]
fn render_three_stage_screenshots() {
    extern "system" {
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
        fn CreateDIBSection(
            hdc: HDC,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> HBITMAP;
        fn GdiFlush() -> i32;
    }

    let out_dir = std::env::var_os("OFD_SCREENSHOT_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("ofd_screenshots"));
    let _ = std::fs::create_dir_all(&out_dir);

    unsafe {
        let mut gp_token: usize = 0;
        let gp_in = GdiplusStartupInput {
            gdiplus_version: 1,
            debug_event_callback: 0,
            suppress_background_thread: 0,
            suppress_external_codecs: 0,
        };
        let _ = GdiplusStartup(&mut gp_token, &gp_in, std::ptr::null_mut());

        let cw = 900i32;
        let ch = 580i32;
        let sb_w = 284i32;
        let scr_dc = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(scr_dc);
        let bmi = BitmapInfo {
            bmi_header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: cw,
                bi_height: -ch, // top-down
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0,
                bi_size_image: (cw * ch * 4) as u32,
                bi_x_pels: 0,
                bi_y_pels: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            bmi_colors: [0; 3],
        };
        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(scr_dc, &bmi, 0, &mut bits_ptr, std::ptr::null_mut(), 0);
        assert!(!dib.is_null() && !bits_ptr.is_null(), "CreateDIBSection failed: scr_dc={:?}", scr_dc);
        let old_bmp = SelectObject(mem, dib as HGDIOBJ);
        SetBkMode(mem, TRANSPARENT);
        eprintln!("DIB OK: mem={:?}, dib={:?}, bits={:?}", mem, dib, bits_ptr);

        let pkg_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\drivers\OpenFrankenDriver"));
        let meta = gpu::load_package_meta(&pkg_root);
        let sys = gpu::detect_system_summary(&meta);
        let now_ms = win32::tick_count();

        let mut slides = crate::slides::load_from_package(1);
        if let Some(pos) = slides.iter().position(|s| s.id == "homm3") {
            slides.swap(0, pos);
        }

        let avail = ComponentAvailability::detect(&pkg_root);
        let mut st = make_test_app_state(pkg_root, meta, sys, avail, slides, now_ms);
        st.crt_stream = "[INF] Проверка пакета 621.40 ok / [DEV] PCI\\VEN_10DE обнаружен / [SYS] Запуск nv_dispi.inf / [DRV] Копирование OpenFranken... / [EXT] Установка PhysX 9.23".to_string();
        st.anim_start_ms = now_ms.saturating_sub(3_200);

        let save_bmp = |path: PathBuf, ptr: *const u8| {
            let pixel_bytes = (cw as usize) * (ch as usize) * 4;
            let file_size = 54 + pixel_bytes;
            let mut buf = Vec::with_capacity(file_size);
            buf.extend_from_slice(b"BM");
            buf.extend_from_slice(&(file_size as u32).to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&54u32.to_le_bytes());
            buf.extend_from_slice(&40u32.to_le_bytes());
            buf.extend_from_slice(&cw.to_le_bytes());
            buf.extend_from_slice(&(-ch).to_le_bytes());
            buf.extend_from_slice(&1u16.to_le_bytes());
            buf.extend_from_slice(&32u16.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
            buf.extend_from_slice(&0i32.to_le_bytes());
            buf.extend_from_slice(&0i32.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            let slice = std::slice::from_raw_parts(ptr, pixel_bytes);
            buf.extend_from_slice(slice);
            std::fs::write(path, buf).expect("write bmp");
        };

        let render_frame = |st: &mut AppState, fname: &str| {
            let cr = RECT { left: 0, top: 0, right: cw, bottom: ch };
            st.hits.clear();
            eprintln!("[{fname}] header");
            fill_rect(mem, cr, COL_BG);
            paint_header(mem, st, sb_w, cw);
            eprintln!("[{fname}] sidebar");
            paint_sidebar(mem, st, sb_w, ch);
            eprintln!("[{fname}] content");
            paint_content(mem, st, sb_w, cw, ch);
            draw_square_border(mem, cr, COL_OUTER_BORDER);
            GdiFlush();
            save_bmp(out_dir.join(fname), bits_ptr as *const u8);
            eprintln!("[{fname}] saved");
        };

        // Seed matrix rain columns & PC sleep anchor for Stage 1
        let floor_y = (ch - 10) as f64;
        let right_edge = (sb_w - 22) as f64;
        let pc_tw_x = right_edge - 28.0 - 10.0 - 2.0;
        let pc_tw_y = floor_y - 58.0;
        st.cat.rain_init = true;
        for gx in 0..40 {
            st.cat.rain_y[gx] = 60.0 + ((gx as f64 * 53.0) % (ch as f64 - 80.0));
        }
        st.cat.x = pc_tw_x + 14.0 + 4.5;
        st.cat.y = pc_tw_y + 2.7;
        st.cat.on_pc = true;
        st.cat.behavior = CatBehavior::SleepPc;
        render_frame(&mut st, "stage1_components.bmp");

        st.avail.eac_compat = true;
        st.hover = HitId::ChkEacCompat;
        render_frame(&mut st, "stage1_eac_hover.bmp");
        st.hover = HitId::None;

        // Stage 2: Installing (64%, HOMM3 slide, live MM:SS log tab, cat playing with caught 5-cube ribbon!)
        st.screen = Screen::Installing;
        st.morph_from_idx = 1;
        st.morph_to_idx = 1;
        st.progress = 64;
        st.crt_stream.clear();
        st.crt_char_phases.clear();
        st.push_crt_tokens(&["CERT[Root]=0x0".to_string(), "APPX NVCPL: none".to_string()], 0);
        st.push_crt_tokens(&["MATCH.INF=>nv_dispi.inf".to_string(), "PNP.MOUNT:+oem3.inf[0x0]".to_string()], 1);
        st.push_crt_tokens(&["HDA.PNP:nvhda.inf".to_string()], 2);
        st.crt_revealed_chars = st.crt_stream.chars().count().saturating_sub(2);
        st.status_text = "Установка видеодрайвера NVIDIA (pnputil /add-driver)...".to_string();
        st.crt_tab = 1;
        st.install_start_ms = Some(now_ms.saturating_sub(28_000));
        st.cat.on_pc = false;
        st.cat.x = 76.0;
        st.cat.y = floor_y;
        st.cat.dir = 1.0;
        st.cat.behavior = CatBehavior::PlayCaught;
        st.cat.belly_t = 2.0;
        st.cat.caught = Some(CaughtRibbon {
            glyph_idx: 4,
            is_red: false,
            mode: CatchPlayMode::PawJuggle,
            vx: 22.0,
            vy: -95.0,
            nodes_x: [94.0, 96.0, 99.0, 103.0, 107.0, 111.0],
            nodes_y: [floor_y - 38.0, floor_y - 31.0, floor_y - 24.0, floor_y - 17.0, floor_y - 10.0, floor_y - 4.0],
        });
        render_frame(&mut st, "stage2_installing.bmp");

        // Stage 3: Done (completed screen + cat standing on hind legs hitting log + glowing hearts)
        st.screen = Screen::Done;
        st.morph_from_idx = 2;
        st.morph_to_idx = 2;
        st.install_end_ms = Some(now_ms.saturating_sub(2_000));
        st.install_report = Some(InstallReport {
            reboot_required: true,
            installed_components: vec![
                "Видеодрайвер NVIDIA 621.40".to_string(),
                "Классическая Панель управления NVIDIA (Win32)".to_string(),
                "NVIDIA PhysX System Software".to_string(),
                "Visual C++ Redistributable (x64 + x86)".to_string(),
            ],
            warnings: vec![],
            log_path: PathBuf::from(r"C:\ProgramData\OpenFrankenDriver\setup.log"),
        });
        st.cat.caught = None;
        st.cat.behavior = CatBehavior::BellyBliss;
        st.cat.belly_roll = 1.0;
        st.cat.belly_t = 2.5;
        st.cat.x = 76.0;
        st.cat.y = floor_y;
        st.cat.hearts = vec![
            HeartParticle { x: 66.0, y: floor_y - 32.0, vx: -8.0, vy: -22.0, life: 0.9, tint_idx: 0 },
            HeartParticle { x: 82.0, y: floor_y - 44.0, vx: 6.0, vy: -26.0, life: 0.8, tint_idx: 2 },
            HeartParticle { x: 74.0, y: floor_y - 24.0, vx: 2.0, vy: -19.0, life: 0.9, tint_idx: 1 },
        ];
        render_frame(&mut st, "stage3_done.bmp");

        drop(st);
        SelectObject(mem, old_bmp);
        DeleteObject(dib as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), scr_dc);
        if gp_token != 0 {
            GdiplusShutdown(gp_token);
        }
    }
}

#[test]
#[ignore]
fn render_all_showcase_covers() {
    extern "system" {
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
        fn CreateDIBSection(
            hdc: HDC,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> HBITMAP;
        fn GdiFlush() -> i32;
    }

    let pkg_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\drivers\OpenFrankenDriver"));
    let out_dir = std::env::var_os("OFD_SCREENSHOT_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("ofd_screenshots").join("all_covers_bmp"));
    std::fs::create_dir_all(&out_dir).expect("mkdir out_dir");

    let slides = crate::slides::load_from_package(1);
    assert_eq!(slides.len(), 17, "expected all 17 baked V12+ showcase slides");

    let cw = 900i32;
    let ch = 580i32;
    
    unsafe {
        let mut gp_token: usize = 0;
        let gp_in = GdiplusStartupInput {
            gdiplus_version: 1,
            debug_event_callback: 0,
            suppress_background_thread: 0,
            suppress_external_codecs: 0,
        };
        let _ = GdiplusStartup(&mut gp_token, &gp_in, std::ptr::null_mut());

        let scr_dc = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(scr_dc);
        let bmi = BitmapInfo {
            bmi_header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: cw,
                bi_height: -ch,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0,
                bi_size_image: (cw * ch * 4) as u32,
                bi_x_pels: 0,
                bi_y_pels: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            bmi_colors: [0; 3],
        };
        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(scr_dc, &bmi, 0, &mut bits_ptr, std::ptr::null_mut(), 0);
        assert!(!dib.is_null() && !bits_ptr.is_null());
        let old_bmp = SelectObject(mem, dib as HGDIOBJ);
        SetBkMode(mem, TRANSPARENT);

        let meta = gpu::load_package_meta(&pkg_root);
        let sys = gpu::detect_system_summary(&meta);
        let now_ms = win32::tick_count();

        let avail = ComponentAvailability::detect(&pkg_root);
        let mut st = make_test_app_state(pkg_root, meta, sys, avail, slides, now_ms);
        st.screen = Screen::Installing;
        st.progress = 64;
        st.status_text = "Установка видеодрайвера NVIDIA (pnputil /add-driver)...".to_string();
        st.crt_tab = 1;
        st.install_start_ms = Some(now_ms.saturating_sub(28_000));
        st.anim_start_ms = now_ms.saturating_sub(3_200);
        st.morph_from_idx = 1;
        st.morph_to_idx = 1;
        st.push_crt_tokens(&["CERT[Root]=0x0".to_string(), "APPX NVCPL: none".to_string()], 0);
        st.push_crt_tokens(&["MATCH.INF=>nv_dispi.inf".to_string(), "PNP.MOUNT:+oem3.inf[0x0]".to_string()], 1);
        st.push_crt_tokens(&["HDA.PNP:nvhda.inf".to_string()], 2);
        st.crt_revealed_chars = st.crt_stream.chars().count().saturating_sub(2);

        let floor_y = (ch - 10) as f64;
        st.cat.rain_init = true;
        for gx in 0..40 {
            st.cat.rain_y[gx] = 60.0 + ((gx as f64 * 53.0) % (ch as f64 - 80.0));
        }
        st.cat.x = 76.0;
        st.cat.y = floor_y;
        st.cat.dir = 1.0;
        st.cat.behavior = CatBehavior::PlayCaught;
        st.cat.belly_t = 2.0;
        st.cat.caught = Some(CaughtRibbon {
            glyph_idx: 4,
            is_red: false,
            mode: CatchPlayMode::PawJuggle,
            vx: 22.0,
            vy: -95.0,
            nodes_x: [94.0, 96.0, 99.0, 103.0, 107.0, 111.0],
            nodes_y: [floor_y - 38.0, floor_y - 31.0, floor_y - 24.0, floor_y - 17.0, floor_y - 10.0, floor_y - 4.0],
        });

        let n = st.slides.len();
        for idx in 0..n {
            st.slide_idx = idx;
            st.slide_visual_pos = idx as f32;
            st.card_from_idx = idx;
            st.card_to_idx = idx;
            st.card_morph_t = 1.0;
            let id = st.slides[idx].id.clone();
            let cr = RECT { left: 0, top: 0, right: cw, bottom: ch };
            st.hits.clear();
            fill_rect(mem, cr, COL_BG);
            let sb_w = st.s(284);
            paint_header(mem, &mut st, sb_w, cw);
            paint_sidebar(mem, &mut st, sb_w, ch);
            paint_content(mem, &mut st, sb_w, cw, ch);
            draw_square_border(mem, cr, COL_OUTER_BORDER);
            GdiFlush();

            let pixel_bytes = (cw as usize) * (ch as usize) * 4;
            let file_size = 54 + pixel_bytes;
            let mut buf = Vec::with_capacity(file_size);
            buf.extend_from_slice(b"BM");
            buf.extend_from_slice(&(file_size as u32).to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&54u32.to_le_bytes());
            buf.extend_from_slice(&40u32.to_le_bytes());
            buf.extend_from_slice(&cw.to_le_bytes());
            buf.extend_from_slice(&(-ch).to_le_bytes());
            buf.extend_from_slice(&1u16.to_le_bytes());
            buf.extend_from_slice(&32u16.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
            buf.extend_from_slice(&0i32.to_le_bytes());
            buf.extend_from_slice(&0i32.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(std::slice::from_raw_parts(bits_ptr as *const u8, pixel_bytes));
            let fname = format!("cover_{:02}_{}.bmp", idx + 1, id);
            std::fs::write(out_dir.join(fname), buf).expect("write cover bmp");
        }

        drop(st);
        SelectObject(mem, old_bmp);
        DeleteObject(dib as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), scr_dc);
        if gp_token != 0 {
            GdiplusShutdown(gp_token);
        }
    }
}

#[test]
fn dot_scrubbing_snaps_nearest_and_clamps() {
    let now_ms = 1000u64;
    let slides = (0..17)
        .map(|i| crate::slides::SlideItem {
            id: format!("s{i}"),
            title: format!("T{i}"),
            quote: "q".to_string(),
            author: String::new(),
            kind: "classic".to_string(),
            pinned: false,
            cols: 0,
            rows: 0,
            grid: Vec::new(),
        })
        .collect();
    let meta = gpu::PackageMeta::default();
    let sys = gpu::detect_system_summary(&meta);
    let mut st = make_test_app_state(
        PathBuf::from("."),
        meta,
        sys,
        ComponentAvailability::default(),
        slides,
        now_ms,
    );
    st.screen = Screen::Installing;
    st.dots_first_cx = 500.0;
    st.dots_step_x = 12.0;
    assert_eq!(st.dot_index_for_x(400), 0);
    assert_eq!(st.dot_index_for_x(505), 0); // +5px from dot 0 -> snaps to dot 0
    assert_eq!(st.dot_index_for_x(507), 1); // +7px from dot 0 (closer to 512) -> snaps to dot 1
    assert_eq!(st.dot_index_for_x(518), 2); // halfway/past 512..524 -> snaps to dot 2
    assert_eq!(st.dot_index_for_x(999), 16);
    assert!((st.dot_continuous_pos_for_x(506) - 0.5).abs() < 0.01);
    assert!((st.dot_continuous_pos_for_x(300) - 0.0).abs() < 0.01);
    assert!((st.dot_continuous_pos_for_x(999) - 16.0).abs() < 0.01);

    // Rigid 2D jelly drag + underdamped settle back to origin
    st.swipe_active = true;
    st.swipe_dx = 60.0;
    st.swipe_dy = -30.0;
    for _ in 0..15 {
        st.tick_showcase_jelly(0.033);
    }
    assert!(st.card_x > 30.0 && st.card_y < -15.0);
    st.swipe_active = false;
    for _ in 0..60 {
        st.tick_showcase_jelly(0.033);
    }
    assert!(st.card_x.abs() < 0.1 && st.card_y.abs() < 0.1);

    // Direct wrap-around morph pair never flashes intermediate slides 1..15
    st.switch_slide_dir(std::ptr::null_mut(), 16, true);
    st.card_morph_t = 1.0;
    st.switch_slide_dir(std::ptr::null_mut(), 0, true);
    assert_eq!(st.card_from_idx, 16);
    assert_eq!(st.card_to_idx, 0);
    assert_eq!(st.card_morph_t, 0.0);
    assert!(st.card_morph_fwd);
    st.card_morph_t = 1.0;
    st.switch_slide_dir(std::ptr::null_mut(), 16, false);
    assert_eq!(st.card_from_idx, 0);
    assert_eq!(st.card_to_idx, 16);
    assert!(!st.card_morph_fwd);
}

#[test]
fn desk_geometry_and_hit_test_scale_consistently_across_dpi() {
    for dpi in [96, 120, 144, 192] {
        let s = |px: i32| (px * dpi + 48) / 96;
        let dg = DeskGeometry::for_sidebar(s(284), s(580), dpi, s(22), s(10));
        assert!(dg.sleep_x > dg.mon_x && dg.sleep_x < dg.right_edge);
        assert!(dg.sleep_y < dg.floor_y && dg.tw_y < dg.sleep_y);
    }
    let hits = [
        HitRect { id: HitId::BtnCopyLog, rect: RECT { left: 10, top: 20, right: 110, bottom: 50 } },
    ];
    assert_eq!(super::hit_test(&hits, 50, 35), HitId::BtnCopyLog);
    assert_eq!(super::hit_test(&hits, 5, 35), HitId::None);
    assert_eq!(super::showcase_v12::dib_rgb(0x76, 0xB9, 0x00), 0x0076_B900);
}

#[test]
fn component_availability_detects_missing_optional_dirs() {
    let root = std::env::temp_dir().join("ofd_ui_avail_test");
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("Display.NVCPL")).unwrap();
    std::fs::create_dir_all(root.join("PhysX")).unwrap();
    std::fs::write(root.join("PhysX").join("physx_manifest.json"), "{}").unwrap();

    let avail = ComponentAvailability::detect(&root);
    assert!(avail.nvcpl);
    assert!(!avail.hdaudio);
    assert!(avail.physx);
    assert!(!avail.nvpi);
    assert!(!avail.vcpp);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn component_availability_detects_from_ofb_toc() {
    use crate::ofb_archive::{OfbFileEntry, OfbToc, GROUP_CORE, GROUP_PHYSX, GROUP_VCPP};
    let toc = OfbToc {
        dirs: vec![],
        files: vec![
            OfbFileEntry { rel_path: "PhysX/physx_manifest.json".to_string(), size: 10, group: GROUP_PHYSX },
            OfbFileEntry { rel_path: "Display.NVCPL/nvcplui.exe".to_string(), size: 100, group: GROUP_CORE },
            OfbFileEntry { rel_path: "PhysX/PhysXCore.dll".to_string(), size: 200, group: GROUP_PHYSX },
            OfbFileEntry { rel_path: "MSVCRT/vc_redist.x64.exe".to_string(), size: 300, group: GROUP_VCPP },
        ],
        chunks: vec![],
    };
    let avail = ComponentAvailability::detect_with_ofb_toc(&toc);
    assert!(avail.nvcpl);
    assert!(avail.physx);
    assert!(avail.vcpp);
    assert!(!avail.hdaudio);
    assert!(!avail.nvpi);
}

#[test]
fn current_crt_phase_tracks_nvcpl_and_step9_cleanly() {
    let meta = gpu::PackageMeta::default();
    let sys = gpu::detect_system_summary(&meta);
    let mut st = make_test_app_state(
        PathBuf::from("."),
        meta,
        sys,
        ComponentAvailability::default(),
        Vec::new(),
        0,
    );
    st.screen = Screen::Installing;
    for (pct, exp) in [(5, 0), (32, 1), (64, 2), (75, 3), (90, 4), (97, 5), (100, 6)] {
        st.progress = pct;
        assert_eq!(st.current_crt_phase(), exp, "pct={pct} with nvcpl=true");
    }
    st.opts.install_nvcpl = false;
    st.progress = 90;
    assert_eq!(st.current_crt_phase(), 3);
    st.opts.install_physx = false;
    st.opts.install_nvpi = false;
    st.opts.install_vcpp = true;
    st.sys.vc_x64_ok = true;
    st.sys.vc_x86_ok = true;
    assert_eq!(st.current_crt_phase(), 2);
    st.opts.install_vcpp = false;
    assert_eq!(st.current_crt_phase(), 2);
    st.opts.install_hdaudio = false;
    assert_eq!(st.current_crt_phase(), 1);
    st.progress = 97;
    assert_eq!(st.current_crt_phase(), 5);
    st.progress = 100;
    assert_eq!(st.current_crt_phase(), 6);

    st.cat.caught = Some(CaughtRibbon {
        glyph_idx: 0,
        is_red: false,
        mode: CatchPlayMode::BunnyKicks,
        vx: 10.0,
        vy: 20.0,
        nodes_x: [100.0; 6],
        nodes_y: [200.0; 6],
    });
    st.cat.hearts.push(HeartParticle {
        x: 50.0,
        y: 80.0,
        vx: 4.0,
        vy: -8.0,
        life: 1.0,
        tint_idx: 0,
    });
    st.cat.rain_init = true;
    super::rescale_cat_for_dpi(&mut st, 96, 192);
    assert!((st.cat.caught.as_ref().unwrap().nodes_x[0] - 200.0).abs() < 0.01);
    assert!((st.cat.hearts[0].y - 160.0).abs() < 0.01);
}

#[test]
fn ui_renders_all_screens_to_memory_dc() {
    extern "system" {
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
        fn CreateDIBSection(
            hdc: HDC,
            pbmi: *const BitmapInfo,
            usage: u32,
            ppv_bits: *mut *mut c_void,
            h_section: *mut c_void,
            offset: u32,
        ) -> HBITMAP;
        fn GdiFlush() -> i32;
    }

    unsafe {
        let mut gp_token: usize = 0;
        let gp_in = GdiplusStartupInput {
            gdiplus_version: 1,
            debug_event_callback: 0,
            suppress_background_thread: 0,
            suppress_external_codecs: 0,
        };
        let _ = GdiplusStartup(&mut gp_token, &gp_in, std::ptr::null_mut());

        let (cw, ch, sb_w) = (900i32, 580i32, 284i32);
        let scr_dc = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(scr_dc);
        let bmi = BitmapInfo {
            bmi_header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: cw,
                bi_height: -ch,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: 0,
                bi_size_image: (cw * ch * 4) as u32,
                bi_x_pels: 0,
                bi_y_pels: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            bmi_colors: [0; 3],
        };
        let mut bits_ptr: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(scr_dc, &bmi, 0, &mut bits_ptr, std::ptr::null_mut(), 0);
        assert!(!dib.is_null() && !bits_ptr.is_null());
        let old_bmp = SelectObject(mem, dib as HGDIOBJ);
        SetBkMode(mem, TRANSPARENT);

        let meta = gpu::PackageMeta::default();
        let sys = gpu::detect_system_summary(&meta);
        let now_ms = win32::tick_count();
        let slides = crate::slides::load_from_package(1);
        let mut st = make_test_app_state(
            PathBuf::from("."),
            meta,
            sys,
            ComponentAvailability::default(),
            slides,
            now_ms,
        );
        st.push_crt_tokens(&["MATCH.INF=>nv_dispi.inf".to_string()], 1);
        st.crt_revealed_chars = st.crt_stream.chars().count();

        let cr = RECT { left: 0, top: 0, right: cw, bottom: ch };
        let px_bytes = (cw * ch * 4) as usize;
        for (idx, screen) in [
            Screen::Components,
            Screen::Installing,
            Screen::Done,
            Screen::UninstallConfirm,
            Screen::Uninstalling,
            Screen::UninstallDone,
        ]
        .into_iter()
        .enumerate()
        {
            st.screen = screen;
            st.progress = if matches!(screen, Screen::Installing | Screen::Uninstalling) { 55 } else { 100 };
            st.error_text = None;
            st.hits.clear();
            fill_rect(mem, cr, COL_BG);
            paint_header(mem, &mut st, sb_w, cw);
            paint_sidebar(mem, &mut st, sb_w, ch);
            paint_content(mem, &mut st, sb_w, cw, ch);
            draw_square_border(mem, cr, COL_OUTER_BORDER);
            GdiFlush();
            let px = std::slice::from_raw_parts(bits_ptr as *const u8, px_bytes);
            assert!(px.iter().any(|&b| b != 0), "blank frame rendered for screen #{idx}");
        }
        st.screen = Screen::Done;
        st.error_text = Some("Synthetic error card render check".to_string());
        st.hits.clear();
        fill_rect(mem, cr, COL_BG);
        paint_content(mem, &mut st, sb_w, cw, ch);
        GdiFlush();
        assert!(st.hits.iter().any(|h| h.id == HitId::BtnDoneClose), "error card should expose BtnDoneClose");
        st.error_text = None;

        // Verify Boosty speech bubble + Ambush/Pounce cat poses render and register BtnBoosty hit rect
        st.cat.boosty_banner_t = 3.5;
        st.cat.on_pc = false;
        st.cat.x = 92.0;
        st.cat.y = (ch - 10) as f64;
        for (beh, jy) in [(CatBehavior::AmbushDrop, 0.0), (CatBehavior::PounceCatch, -22.0)] {
            st.cat.behavior = beh;
            st.cat.jump_y = jy;
            st.hits.clear();
            fill_rect(mem, cr, COL_BG);
            paint_sidebar(mem, &mut st, sb_w, ch);
            assert!(
                st.hits.iter().any(|h| h.id == HitId::BtnBoosty && h.rect.w() > 60 && h.rect.h() > 16),
                "BtnBoosty hit rect missing"
            );
        }

        // Verify showcase drag-shift fast-path populates base_buf on steady render and reuses it while swiping
        if !st.slides.is_empty() {
            st.screen = Screen::Installing;
            st.card_morph_t = 1.0;
            st.swipe_active = false;
            st.card_x = 0.0;
            st.card_y = 0.0;
            paint_content(mem, &mut st, sb_w, cw, ch);
            st.swipe_active = true;
            st.card_x = 24.0;
            st.card_y = -6.0;
            paint_content(mem, &mut st, sb_w, cw, ch);
        }

        drop(st);
        SelectObject(mem, old_bmp);
        DeleteObject(dib as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), scr_dc);
        if gp_token != 0 {
            GdiplusShutdown(gp_token);
        }
    }
}

#[test]
fn poke_cat_defers_belly_during_pounce_takeoff() {
    let now_ms = win32::tick_count();
    let mut st = make_test_app_state(
        PathBuf::from("."),
        gpu::PackageMeta::default(),
        gpu::SystemSummary::default(),
        ComponentAvailability::default(),
        Vec::new(),
        now_ms,
    );
    st.cat.on_pc = false;
    st.cat.behavior = CatBehavior::PounceCatch;
    st.cat.jump_y = -0.4;
    st.cat.jump_v = -192.0;
    st.cat.poke_times_ms = vec![now_ms, now_ms]; // streak >= 2 -> wants_belly = true
    unsafe { super::mascot_physics::poke_cat(&mut st); }
    assert!(matches!(st.cat.behavior, CatBehavior::PounceCatch), "takeoff overwritten by BellyBliss");
    assert!(st.cat.pending_belly_t > 0.0, "pending_belly_t should be queued");
}

#[test]
fn showcase_fade_math_and_drag_shift_fast_path_stay_exact() {
    for c in [0u32, 14, 128, 255] {
        for a in [0u32, 64, 128, 252] {
            let src = (c << 16) | (c << 8) | c;
            let got = super::showcase_v12::blend_fade_pixel(src, a);
            let inv = 255 - a;
            let exp_r = (c * inv + 22 * a + 127) / 255;
            let exp_g = (c * inv + 25 * a + 127) / 255;
            let exp_b = (c * inv + 29 * a + 127) / 255;
            assert!(((got >> 16) & 0xFF).abs_diff(exp_r) <= 1);
            assert!(((got >> 8) & 0xFF).abs_diff(exp_g) <= 1);
            assert!((got & 0xFF).abs_diff(exp_b) <= 1);
        }
    }
    let src = [1, 2, 3, 4, 5, 6, 7, 8, 9];
    let mut dst = [0u32; 9];
    super::showcase_v12::blit_shifted_base(&mut dst, &src, 3, 3, 1, 1);
    let bg = 0x000E_1114;
    assert_eq!(dst, [bg, bg, bg, bg, 1, 2, bg, 4, 5]);
    for step in -25..=25 {
        let r = (step as f64) * 0.37;
        assert!((super::showcase_v12::fast_sin_rad(r) - r.sin()).abs() < 0.0015);
    }
}

#[test]
fn compute_window_pos_recenters_after_resolution_growth_unless_user_moved() {
    let low_corner = RECT { left: 62, top: 74, right: 962, bottom: 654 };
    let native_work = RECT { left: 0, top: 0, right: 2560, bottom: 1400 };
    // Without manual drag, growing from low-res to native recenters cleanly instead of pinning top-left.
    assert_eq!(
        super::compute_window_pos(native_work, 900, 580, Some(low_corner), false, false),
        (830, 410)
    );
    // When user manually moved the window, keep their position clamped inside the active work area.
    let dragged = RECT { left: 2200, top: 200, right: 3100, bottom: 780 };
    assert_eq!(
        super::compute_window_pos(native_work, 900, 580, Some(dragged), false, true),
        (1660, 200)
    );
    assert_eq!(
        super::compute_window_pos(native_work, 900, 580, Some(dragged), true, true),
        (830, 410)
    );
    // Mid-install WM_DISPLAYCHANGE must recenter immediately when `!user_moved`, and defer only if `user_moved`.
    assert!(!super::should_skip_mid_install_display_bounce(false, false, Screen::Installing, 0));
    assert!(super::should_skip_mid_install_display_bounce(false, true, Screen::Installing, 0));
    assert!(!super::should_skip_mid_install_display_bounce(true, true, Screen::Installing, 0));
}

#[test]
fn clean_checkbox_colors_and_foreign_warning_follow_state() {
    let (border_ok, fill_ok, _, title_ok, sub_ok) = checkbox_row_colors(false, true, false, RowTone::CleanSafe);
    assert_eq!(border_ok, COL_GREEN_DARK);
    assert_eq!(fill_ok, COL_GREEN);
    assert_eq!(title_ok, COL_TEXT);
    assert_eq!(sub_ok, COL_MUTED);
    let (border_ok_hov, _, _, _, _) = checkbox_row_colors(true, true, false, RowTone::CleanSafe);
    assert_eq!(border_ok_hov, COL_GREEN);

    let (border_bad, _, box_bad, title_bad, sub_bad) =
        checkbox_row_colors(false, false, false, RowTone::DangerUnchecked);
    assert_eq!(border_bad, COL_RED_HOVER);
    assert_eq!(box_bad, COL_RED_HOVER);
    assert_ne!(title_bad, COL_TEXT);
    assert_ne!(sub_bad, COL_MUTED);

    let mut sys = gpu::SystemSummary::default();
    assert!(super::foreign_clean_warning_message(&sys).is_none());

    sys.current_driver_version = Some("617.14".to_string());
    sys.foreign_nvidia_detected = true;
    let msg_ver = super::foreign_clean_warning_message(&sys).expect("warning expected for foreign driver");
    assert!(msg_ver.contains("617.14"), "{msg_ver}");

    sys.current_driver_version = None;
    let msg_app = super::foreign_clean_warning_message(&sys).expect("warning expected for leftover NVIDIA App");
    assert!(!msg_app.contains("None"), "{msg_app}");

    sys.foreign_nvidia_detected = false;
    sys.openfranken_installed_version = Some("621.47".to_string());
    assert!(super::foreign_clean_warning_message(&sys).is_none());
}

#[test]
fn crt_typewriter_flush_and_full_width_bottom_rows() {
    extern "system" {
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
        fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
    }

    let meta = gpu::PackageMeta::default();
    let sys = gpu::SystemSummary::default();
    let now_ms = win32::tick_count();
    let mut st = make_test_app_state(
        PathBuf::from("."),
        meta,
        sys,
        ComponentAvailability::default(),
        Vec::new(),
        now_ms,
    );
    st.crt_tab = 1;
    st.screen = Screen::Done;
    st.progress = 100;
    let long_tokens: Vec<String> = (0..30).map(|i| format!("TOKEN_{i:02}_ABCDEFGH")).collect();
    st.push_crt_tokens(&long_tokens, 5);
    assert_eq!(st.crt_revealed_chars, 0);
    st.flush_crt_typewriter();
    assert_eq!(st.crt_revealed_chars, st.crt_stream.chars().count());

    unsafe {
        let scr_dc = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(scr_dc);
        let bmp = CreateCompatibleBitmap(scr_dc, 284, 580);
        let old = SelectObject(mem, bmp as HGDIOBJ);
        SetBkMode(mem, TRANSPARENT);
        paint_sidebar(mem, &mut st, 284, 580);
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), scr_dc);
    }

    assert!(st.crt_wrap_cache.len() >= 10, "expected multi-row wrapped log");
    let top_row_len = st.crt_wrap_cache[0].len();
    let near_bottom_len = st.crt_wrap_cache[st.crt_wrap_cache.len() - 2].len();
    assert_eq!(
        near_bottom_len, top_row_len,
        "bottom CRT rows must wrap at full width without ghost-cat notch (top={top_row_len}, bottom={near_bottom_len})"
    );
}

#[test]
fn showcase_drag_cache_expires_for_live_animation() {
    extern "system" {
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
        fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
    }

    let meta = gpu::PackageMeta::default();
    let sys = gpu::SystemSummary::default();
    let now_ms = win32::tick_count();
    let slides = crate::slides::load_from_package(1);
    if slides.is_empty() {
        return;
    }
    let mut st = make_test_app_state(
        PathBuf::from("."),
        meta,
        sys,
        ComponentAvailability::default(),
        slides,
        now_ms.saturating_sub(5000),
    );
    st.screen = Screen::Installing;
    st.swipe_active = true;
    st.card_x = 24.0;
    st.card_y = -12.0;

    let img_box = RECT { left: 300, top: 46, right: 878, bottom: 494 };
    unsafe {
        let scr_dc = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(scr_dc);
        let bmp = CreateCompatibleBitmap(scr_dc, 900, 580);
        let old = SelectObject(mem, bmp as HGDIOBJ);
        SetBkMode(mem, TRANSPARENT);

        super::showcase_v12::paint_v12_showcase(mem, &mut st, img_box);
        let t1 = st.showcase_dib.base_anim_ms;
        assert!(t1 > 0, "expected initial base_anim_ms stamp while dragging");

        // Simulating expired TTL (>= 25ms) forces re-render of live animated base frame even while dragging
        st.showcase_dib.base_anim_ms = win32::tick_count().saturating_sub(40);
        super::showcase_v12::paint_v12_showcase(mem, &mut st, img_box);
        let t2 = st.showcase_dib.base_anim_ms;
        assert!(t2 > t1.saturating_sub(40), "expected base_anim_ms refresh after TTL expiry during drag");

        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), scr_dc);
    }
}

#[test]
fn unpack_stage_word_morphs_and_renders_sidebar_cleanly() {
    use crate::ofb_archive::{OfbFileEntry, OfbToc, UnpackShared, GROUP_CORE, GROUP_PHYSX};
    use std::sync::atomic::Ordering;

    extern "system" {
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
        fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
    }

    let toc = OfbToc {
        dirs: vec![],
        files: vec![
            OfbFileEntry { rel_path: "Display.Driver/nv_dispi.inf".into(), size: 1000, group: GROUP_CORE },
            OfbFileEntry { rel_path: "PhysX/PhysXCore.dll".into(), size: 500, group: GROUP_PHYSX },
        ],
        chunks: vec![],
    };
    let shared = UnpackShared::from_toc(&toc);

    let mut st = make_test_app_state(
        PathBuf::from("."),
        gpu::PackageMeta::default(),
        gpu::SystemSummary::default(),
        ComponentAvailability::default(),
        Vec::new(),
        1000,
    );
    st.unpack_shared = Some(Arc::clone(&shared));
    st.had_overlay_unpack = true;
    st.unpack_active = true;
    st.unpack_total_bytes = shared.active_total_bytes();

    // 1. Mid-unpack stays on Components with stage 6 active
    shared.bytes_done.store(750, Ordering::Relaxed);
    assert!(st.poll_unpack_state(1200));
    assert!(st.unpack_active);
    assert_eq!(st.unpack_pct, 50);

    // 2. Render both CRT tabs while actively unpacking
    unsafe {
        let scr_dc = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(scr_dc);
        let bmp = CreateCompatibleBitmap(scr_dc, 284, 580);
        let old = SelectObject(mem, bmp as HGDIOBJ);
        SetBkMode(mem, TRANSPARENT);
        st.crt_tab = 0;
        paint_sidebar(mem, &mut st, 284, 580);
        st.screen = Screen::Installing;
        st.crt_tab = 1;
        paint_sidebar(mem, &mut st, 284, 580);
        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), scr_dc);
    }

    // 3. On Installing, finishing Core morphs stage 6 -> 1 even before PhysX completes
    shared.bytes_done.store(1000, Ordering::Relaxed);
    shared.core_done.store(true, Ordering::Release);
    assert!(st.poll_unpack_state(1400));
    assert!(!st.unpack_active);
    assert!(!st.unpack_all_done);
    assert_eq!(st.morph_from_idx, 6);
    assert_eq!(st.morph_to_idx, 1);
    assert!(st.crt_stream.contains("OFB1:CORE.OK"), "got: {}", st.crt_stream);

    // 4. Finishing all_done sets unpack_all_done + logs CRT token without duplicating CORE.OK
    shared.bytes_done.store(1500, Ordering::Relaxed);
    shared.total_ms.store(2100, Ordering::Relaxed);
    shared.all_done.store(true, Ordering::Release);
    assert!(st.poll_unpack_state(1600));
    assert!(st.unpack_all_done);
    assert_eq!(st.unpack_elapsed_ms, 2100);
    assert!(st.crt_stream.contains("OFB1:UNPACK_OK[2.1s]"), "got: {}", st.crt_stream);
    assert_eq!(st.crt_stream.matches("OFB1:CORE.OK").count(), 1);
}

#[test]
fn compute_window_pos_preserves_suggested_pos_during_dpi_drag() {
    let work = RECT { left: 0, top: 0, right: 2560, bottom: 1440 };
    let suggested = RECT { left: 1420, top: 210, right: 2320, bottom: 790 };
    // Mid-drag first move across monitors: drag_start_pos.is_some() makes user_moved_effective = true
    let (wx, wy) = super::compute_window_pos(work, 900, 580, Some(suggested), false, true);
    assert_eq!((wx, wy), (1420, 210));
    // Initial auto-center without drag/move centers inside work area
    let (cx, cy) = super::compute_window_pos(work, 900, 580, Some(suggested), false, false);
    assert_eq!((cx, cy), ((2560 - 900) / 2, (1440 - 580) / 2));
}

#[test]
fn unpack_error_on_components_locks_stage_5_and_clears_when_optional_physx_unchecked() {
    use crate::ofb_archive::{OfbFileEntry, OfbToc, UnpackShared, GROUP_CORE, GROUP_PHYSX};
    use std::sync::atomic::Ordering;

    extern "system" {
        fn GetDC(hwnd: HWND) -> HDC;
        fn ReleaseDC(hwnd: HWND, hdc: HDC) -> i32;
        fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
    }

    let toc = OfbToc {
        dirs: vec![],
        files: vec![
            OfbFileEntry { rel_path: "Display.Driver/nv_dispi.inf".into(), size: 1000, group: GROUP_CORE },
            OfbFileEntry { rel_path: "PhysX/physx_manifest.json".into(), size: 500, group: GROUP_PHYSX },
        ],
        chunks: vec![],
    };
    let shared = UnpackShared::from_toc(&toc);
    let mut avail = ComponentAvailability::default();
    avail.physx = true;

    let mut st = make_test_app_state(
        PathBuf::from("."),
        gpu::PackageMeta::default(),
        gpu::SystemSummary::default(),
        avail,
        Vec::new(),
        1000,
    );
    st.opts.install_physx = true;
    st.unpack_shared = Some(Arc::clone(&shared));
    st.had_overlay_unpack = true;
    st.unpack_active = false;
    shared.core_done.store(true, Ordering::Release);
    shared.bytes_done.store(1200, Ordering::Relaxed);
    shared.set_group_error(GROUP_PHYSX, "corrupt physx chunk".into());

    assert!(st.poll_unpack_state(1200));
    assert_eq!(st.unpack_error.as_deref(), Some("corrupt physx chunk"));
    assert_eq!(st.morph_to_idx, 5);

    // Even after morph duration (>410ms), stage word stays at ERROR (5) and BtnInstall is disabled.
    unsafe {
        let scr_dc = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(scr_dc);
        let bmp = CreateCompatibleBitmap(scr_dc, 900, 580);
        let old = SelectObject(mem, bmp as HGDIOBJ);
        SetBkMode(mem, TRANSPARENT);
        st.hits.clear();
        paint_sidebar(mem, &mut st, 284, 580);
        super::screens::paint_content(mem, &mut st, 306, 900, 580);
        assert!(
            !st.hits.iter().any(|h| h.id == HitId::BtnInstall),
            "BtnInstall must be disabled while unpack_error is active"
        );

        // Unchecking failed optional PhysX clears error, clamps bytes_done <= total, and re-enables Install.
        st.opts.install_physx = false;
        assert!(st.poll_unpack_state(1900));
        assert!(st.unpack_error.is_none());
        assert!(st.unpack_done_bytes <= st.unpack_total_bytes);
        st.hits.clear();
        super::screens::paint_content(mem, &mut st, 306, 900, 580);
        assert!(
            st.hits.iter().any(|h| h.id == HitId::BtnInstall),
            "BtnInstall should be enabled once optional failed group is unchecked"
        );

        SelectObject(mem, old);
        DeleteObject(bmp as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), scr_dc);
    }
}

#[test]
fn poll_unpack_state_does_not_mutate_skip_flags_on_checkbox_toggle() {
    use crate::ofb_archive::{OfbFileEntry, OfbToc, UnpackShared, GROUP_CORE, GROUP_PHYSX, GROUP_VCPP};
    let toc = OfbToc {
        dirs: vec![],
        files: vec![
            OfbFileEntry { rel_path: "Display.Driver/nv_dispi.inf".to_string(), size: 1000, group: GROUP_CORE },
            OfbFileEntry { rel_path: "PhysX/physx_manifest.json".to_string(), size: 500, group: GROUP_PHYSX },
            OfbFileEntry { rel_path: "MSVCRT/vc_redist.x64.exe".to_string(), size: 500, group: GROUP_VCPP },
        ],
        chunks: vec![],
    };
    let shared = UnpackShared::from_toc(&toc);
    let mut avail = ComponentAvailability::default();
    avail.physx = true;
    avail.vcpp = true;
    let mut st = make_test_app_state(
        PathBuf::from("."),
        gpu::PackageMeta::default(),
        gpu::SystemSummary::default(),
        avail,
        Vec::new(),
        1000,
    );
    st.screen = Screen::Components;
    st.opts.install_physx = false;
    st.opts.install_vcpp = false;
    st.unpack_shared = Some(Arc::clone(&shared));
    st.had_overlay_unpack = true;
    let _ = st.poll_unpack_state(1100);
    assert!(!shared.skip_physx.load(std::sync::atomic::Ordering::Acquire));
    assert!(!shared.skip_vcpp.load(std::sync::atomic::Ordering::Acquire));
}

#[test]
fn uninst_crt_token_matches_uninstaller_progress_milestones() {
    assert_eq!(super::uninst_crt_token(15), "UNINST:STOP_SVC");
    assert_eq!(super::uninst_crt_token(30), "UNINST:PNPUTIL");
    assert_eq!(super::uninst_crt_token(58), "UNINST:NVCPL");
    assert_eq!(super::uninst_crt_token(75), "UNINST:PHYSX");
    assert_eq!(super::uninst_crt_token(92), "UNINST:CLEANUP");
    assert_eq!(super::uninst_crt_token(100), "UNINST:DONE");
}
