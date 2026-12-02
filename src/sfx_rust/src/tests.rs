use std::collections::VecDeque;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use ofd_core::win_types::{BitmapInfo, BitmapInfoHeader, HBITMAP, HDC, HGDIOBJ, HWND, RECT};

use super::extract::{
    cleanup_partial_unpack_dir, clear_readonly_if_exists, extract_archive, safe_join, verify_archive_headers, UiShared,
};
use super::sfx_meta::{crc32_ieee, expand_system_drive, inspect_sfx_exe, parse_version_from_exe_name, SfxMeta, SEVENZ_MAGIC};
use super::ui::{render_sfx_03e, AppState, CreateCompatibleDC, DeleteDC, DeleteObject, SelectObject, TRANSPARENT, SetBkMode};

#[test]
fn parses_version_from_exe_filename_and_decodes_magic() {
    assert_eq!(
        parse_version_from_exe_name(Path::new(r"C:\drivers\OpenFrankenDriver_v2_Beta_621.40.exe")),
        Some("621.40".to_string())
    );
    assert_eq!(
        parse_version_from_exe_name(Path::new(r"C:\drivers\OpenFrankenDriver_v2_Beta_625.14.1.exe")),
        Some("625.14.1".to_string())
    );
    assert_eq!(
        parse_version_from_exe_name(Path::new(r"C:\drivers\1000.05-desktop-win10-win11.exe")),
        Some("1000.05".to_string())
    );
    assert_eq!(parse_version_from_exe_name(Path::new(r"C:\drivers\unknown_installer.exe")), None);
    assert_eq!(SEVENZ_MAGIC, [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]);
}

#[test]
fn finds_overlay_meta_and_bounded_7z_with_trailing_signature() {
    let dir = std::env::temp_dir().join("ofd_sfx_test_tmp");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // Build minimal synthetic PE header + 1 section ending at raw_end=512
    let mut pe = vec![0u8; 512];
    pe[0] = b'M';
    pe[1] = b'Z';
    pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes()); // 1 section
    pe[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes()); // opt header size
    let sec = 0x80 + 24 + 0x70;
    pe[sec + 16..sec + 20].copy_from_slice(&256u32.to_le_bytes()); // SizeOfRawData
    pe[sec + 20..sec + 24].copy_from_slice(&256u32.to_le_bytes()); // PointerToRawData -> raw_end = 512

    // Inject false 7z magic INSIDE PE section data to prove PE boundary skipping works!
    pe[260..266].copy_from_slice(&SEVENZ_MAGIC);

    let cfg = b";!@OFD@!1\nversion=625.10\ninstall_dir=C:\\NVIDIA\\OpenFrankenDriver\\625.10\n;!@OFD_END@!\n";
    let mut fake_7z = [0u8; 64];
    fake_7z[0..6].copy_from_slice(&SEVENZ_MAGIC);
    fake_7z[6] = 0x00;
    fake_7z[7] = 0x04;
    fake_7z[12..20].copy_from_slice(&20u64.to_le_bytes()); // next_offset
    fake_7z[20..28].copy_from_slice(&12u64.to_le_bytes()); // next_size -> total archive = 32+20+12 = 64
    let hdr_crc = crc32_ieee(&fake_7z[12..32]);
    fake_7z[8..12].copy_from_slice(&hdr_crc.to_le_bytes());

    let fake_authenticode_sig = vec![0xAAu8; 128];

    let test_exe = dir.join("dummy_sfx.exe");
    let mut all = Vec::new();
    all.extend_from_slice(&pe);
    all.extend_from_slice(cfg);
    all.extend_from_slice(&fake_7z);
    all.extend_from_slice(&fake_authenticode_sig);
    fs::write(&test_exe, all).unwrap();

    let meta = inspect_sfx_exe(&test_exe).unwrap();
    assert_eq!(meta.version, "625.10");
    assert_eq!(meta.install_dir, PathBuf::from(r"C:\NVIDIA\OpenFrankenDriver\625.10"));
    assert_eq!(meta.archive_offset, 512 + cfg.len() as u64);
    assert_eq!(meta.archive_len, 64);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn inspect_sfx_exe_rejects_missing_version_metadata() {
    let dir = std::env::temp_dir().join("ofd_sfx_nover_test");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mut pe = vec![0u8; 512];
    pe[0] = b'M';
    pe[1] = b'Z';
    pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    pe[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes());
    let sec = 0x80 + 24 + 0x70;
    pe[sec + 16..sec + 20].copy_from_slice(&256u32.to_le_bytes());
    pe[sec + 20..sec + 24].copy_from_slice(&256u32.to_le_bytes());

    let mut hdr = vec![0u8; 32];
    hdr[..6].copy_from_slice(&SEVENZ_MAGIC);
    let exe = dir.join("unmarked_installer.exe");
    let mut blob = pe;
    blob.extend_from_slice(&hdr);
    fs::write(&exe, blob).unwrap();
    assert!(inspect_sfx_exe(&exe).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn safe_join_blocks_reserved_names_and_ads_and_rejects_truncated_7z() {
    let base = Path::new(r"C:\Temp\ofd_test");
    assert!(safe_join(base, "Display.Driver/foo.txt:ads").is_err());
    assert!(safe_join(base, "CON").is_err());
    assert!(safe_join(base, "Display.Driver/NUL.txt").is_err());
    assert!(safe_join(base, "bad_trailing.").is_err());
    assert!(safe_join(base, "Display.Driver/nv_dispi.inf").is_ok());

    let dir = std::env::temp_dir().join(format!("ofd_trunc_test_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mut pe = vec![0u8; 512];
    pe[0] = b'M';
    pe[1] = b'Z';
    pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    pe[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes());
    let sec = 0x80 + 24 + 0x70;
    pe[sec + 16..sec + 20].copy_from_slice(&256u32.to_le_bytes());
    pe[sec + 20..sec + 24].copy_from_slice(&256u32.to_le_bytes());
    let mut trunc_7z = [0u8; 40];
    trunc_7z[0..6].copy_from_slice(&SEVENZ_MAGIC);
    trunc_7z[12..20].copy_from_slice(&1000u64.to_le_bytes());
    trunc_7z[20..28].copy_from_slice(&500u64.to_le_bytes());
    let trunc_exe = dir.join("trunc.exe");
    let mut all = pe;
    all.extend_from_slice(&trunc_7z);
    fs::write(&trunc_exe, all).unwrap();
    assert!(inspect_sfx_exe(&trunc_exe).is_err());
    let _ = fs::remove_dir_all(&dir);
}

fn render_sfx_frame_to_vec(cw: i32, ch: i32) -> Vec<u8> {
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

    let mut rec = VecDeque::new();
    rec.push_back(r"Display.Driver\nv_dispi.inf".to_string());
    rec.push_back(r"Display.Driver\nvwgf2umx.dll".to_string());
    let shared = Arc::new(UiShared {
        current_file: Mutex::new(r"Display.Driver\nvlddmkm.sys".to_string()),
        recent_files: Mutex::new(rec),
        error: Mutex::new(None),
        bytes_done: AtomicU64::new(412 * 1024 * 1024),
        total_bytes: AtomicU64::new(645 * 1024 * 1024),
        cancel: AtomicBool::new(false),
        done: AtomicBool::new(false),
        window_alive: AtomicBool::new(true),
    });
    let mut st = AppState {
        install_dir_str: r"C:\NVIDIA\OpenFrankenDriver\621.40".to_string(),
        dpi: 96,
        font_dpi: 0,
        cached_fonts: [std::ptr::null_mut(); 3],
        last_work_w: 0,
        last_work_h: 0,
        hover_close: false,
        close_rect: RECT::default(),
        started_at: Instant::now(),
        shared,
        backbuf: Default::default(),
    };

    unsafe {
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

        render_sfx_03e(mem, cw, ch, &mut st);
        GdiFlush();

        let px_bytes = (cw * ch * 4) as usize;
        let out = std::slice::from_raw_parts(bits_ptr as *const u8, px_bytes).to_vec();

        SelectObject(mem, old_bmp);
        DeleteObject(dib as HGDIOBJ);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), scr_dc);
        out
    }
}

#[test]
fn sfx_ui_renders_progress_frame_to_memory_dc() {
    let px = render_sfx_frame_to_vec(520, 156);
    assert_eq!(px.len(), 520 * 156 * 4);
    assert!(px.iter().any(|&b| b != 0), "rendered SFX frame must contain non-zero pixels");
}

#[test]
#[ignore]
fn render_sfx_03e_screenshot() {
    let cw = 520i32;
    let ch = 156i32;
    let raw = render_sfx_frame_to_vec(cw, ch);
    let px_bytes = raw.len();
    let file_size = 54 + px_bytes;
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
    buf.extend_from_slice(&(px_bytes as u32).to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0i32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&raw);
    let out_dir = std::env::var_os("OFD_SCREENSHOT_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("ofd_screenshots"));
    let _ = fs::create_dir_all(&out_dir);
    fs::write(out_dir.join("sfx_03e.bmp"), &buf).unwrap();
}

#[test]
fn safe_join_blocks_traversal_and_readonly_overwrite_works() {
    let root = std::env::temp_dir().join("ofd_sfx_ro_test");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    assert!(safe_join(&root, "../evil.exe").is_err());
    assert!(safe_join(&root, r"C:\Windows\System32\cmd.exe").is_err());
    assert!(safe_join(&root, "/etc/passwd").is_err());
    assert_eq!(
        safe_join(&root, "Display.Driver/nv_dispi.inf").unwrap(),
        root.join("Display.Driver").join("nv_dispi.inf")
    );

    let fpath = root.join("ro_test.txt");
    fs::write(&fpath, b"old").unwrap();
    let mut perms = fs::metadata(&fpath).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&fpath, perms).unwrap();

    clear_readonly_if_exists(&fpath);
    fs::write(&fpath, b"new").unwrap();
    assert_eq!(fs::read(&fpath).unwrap(), b"new");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn expands_system_drive_in_sfx_install_dir() {
    let out = expand_system_drive(r"%SystemDrive%\NVIDIA\OpenFrankenDriver\621.40");
    assert!(!out.contains("%SystemDrive%"));
    assert!(out.ends_with(r"\NVIDIA\OpenFrankenDriver\621.40"));
}

#[test]
fn cleanup_partial_unpack_dir_removes_nested_readonly_files() {
    let parent = std::env::temp_dir().join(format!("ofd_sfx_ro_dir_{}", std::process::id()));
    let dir = parent.join("621.40");
    let sub = dir.join("Display.NVCPL");
    let _ = fs::remove_dir_all(&parent);
    fs::create_dir_all(&sub).unwrap();
    fs::write(dir.join(".ofd_sfx_unpack"), b"1\n").unwrap();
    let eula = sub.join("EULA.txt");
    fs::write(&eula, b"eula").unwrap();
    let mut perms = fs::metadata(&eula).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&eula, perms).unwrap();

    cleanup_partial_unpack_dir(&dir);
    assert!(!dir.exists());
    assert!(!parent.exists());

    // Also verifies ...\NVIDIA\OpenFrankenDriver\<ver> removes empty NVIDIA root while preserving user files there.
    let gp = std::env::temp_dir().join(format!("ofd_sfx_gp_{}", std::process::id())).join("NVIDIA");
    let ofd_p = gp.join("OpenFrankenDriver");
    let vdir = ofd_p.join("621.40");
    let _ = fs::remove_dir_all(gp.parent().unwrap());
    fs::create_dir_all(&vdir).unwrap();
    fs::write(vdir.join(".ofd_sfx_unpack"), b"1\n").unwrap();
    cleanup_partial_unpack_dir(&vdir);
    assert!(!gp.exists(), "empty NVIDIA grandparent folder must be removed");

    fs::create_dir_all(&vdir).unwrap();
    fs::write(vdir.join(".ofd_sfx_unpack"), b"1\n").unwrap();
    let keep = gp.join("user_driver_backup.exe");
    fs::write(&keep, b"user").unwrap();
    cleanup_partial_unpack_dir(&vdir);
    assert!(!ofd_p.exists());
    assert!(keep.is_file(), "user file in NVIDIA root must be preserved");
    let _ = fs::remove_dir_all(gp.parent().unwrap());
}

#[test]
#[ignore]
fn verify_real_monolithic_exe_extracts() {
    let exe = std::env::var_os("OFD_TEST_EXE")
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .unwrap_or_else(|| {
            let mut cands: Vec<PathBuf> = Vec::new();
            for dir in [Path::new(r"C:\drivers"), Path::new(".."), Path::new("../..")] {
                if let Ok(rd) = fs::read_dir(dir) {
                    for ent in rd.flatten() {
                        let p = ent.path();
                        if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                            if name.starts_with("OpenFrankenDriver_v2_Beta_") && name.ends_with(".exe") {
                                cands.push(p);
                            }
                        }
                    }
                }
            }
            cands.sort_by_key(|p| fs::metadata(p).and_then(|m| m.modified()).ok());
            cands.pop().unwrap_or_else(|| PathBuf::from(r"C:\drivers\OpenFrankenDriver_v2_Beta_missing.exe"))
        });
    assert!(exe.is_file(), "Monolithic exe missing (pass OFD_TEST_EXE): {}", exe.display());
    let meta = inspect_sfx_exe(&exe).expect("inspect_sfx_exe failed on signed monolithic exe");
    assert!(!meta.version.is_empty(), "empty OFD metadata version");
    assert!(
        meta.install_dir.to_string_lossy().ends_with(&format!(r"\NVIDIA\OpenFrankenDriver\{}", meta.version)),
        "unexpected install_dir: {}",
        meta.install_dir.display()
    );

    let out_dir = std::env::temp_dir().join("ofd_verify_turbo_extract");
    let _ = fs::remove_dir_all(&out_dir);
    let shared = UiShared::new();
    let extract_meta = SfxMeta {
        version: meta.version.clone(),
        install_dir: out_dir.clone(),
        archive_offset: meta.archive_offset,
        archive_len: meta.archive_len,
    };

    let t0 = Instant::now();
    extract_archive(&exe, &extract_meta, &shared).expect("sevenz-turbo full extraction failed");
    let elapsed = t0.elapsed().as_secs_f64();

    assert!(out_dir.join("setup.exe").is_file(), "setup.exe missing after extract");
    assert!(out_dir.join("PhysX").join("physx_manifest.json").is_file(), "physx_manifest.json missing");
    let pkg_meta = fs::read_to_string(out_dir.join("Showcase").join("package_meta.json")).expect("package_meta.json");
    assert!(pkg_meta.contains(&meta.version), "package_meta.json missing version {}: {pkg_meta}", meta.version);
    let extract_json_str = |key: &str, default_val: &str| -> String {
        let needle = format!("\"{key}\"");
        if let Some(pos) = pkg_meta.find(&needle) {
            if let Some(colon) = pkg_meta[pos + needle.len()..].find(':') {
                let rest = pkg_meta[pos + needle.len() + colon + 1..].trim_start();
                if let Some(after_q) = rest.strip_prefix('"') {
                    if let Some(end_q) = after_q.find('"') {
                        return after_q[..end_q].to_string();
                    }
                }
            }
        }
        default_val.to_string()
    };
    let disp_inf = extract_json_str("display_inf", "nv_dispi.inf");
    let cat_file = extract_json_str("catalog_file", "nv_disp.cat");
    assert!(out_dir.join("Display.Driver").join(&disp_inf).is_file(), "{disp_inf} missing");
    assert!(out_dir.join("Display.Driver").join(&cat_file).is_file(), "{cat_file} missing");

    let bytes_done = shared.bytes_done.load(Ordering::Relaxed);
    let total_bytes = shared.total_bytes.load(Ordering::Relaxed);
    assert_eq!(bytes_done, total_bytes, "bytes_done != total_bytes");
    eprintln!(
        "REAL_MONOLITHIC_VERIFY_OK: version={}, elapsed={:.3}s, bytes={}/{}, install_dir={}",
        meta.version,
        elapsed,
        bytes_done,
        total_bytes,
        meta.install_dir.display()
    );
    let _ = fs::remove_dir_all(&out_dir);
}

#[test]
fn sfx_cli_guard_rejects_setup_only_dev_flags_and_allows_runtime_flags() {
    for dev_args in [
        vec!["--dry-run".to_string()],
        vec!["--validate-package".to_string()],
        vec!["--package-dir".to_string(), r"C:\Temp\pkg".to_string()],
    ] {
        let cli = ofd_core::cli::parse_cli_args(&dev_args, true);
        assert!(cli.unknown.is_empty(), "unexpected unknown in {dev_args:?}");
        assert!(crate::validate_sfx_cli_guard(&cli).is_err(), "expected guard failure for {dev_args:?}");
    }

    for runtime_args in [
        vec!["--silent".to_string(), "--clean".to_string(), "--lang=en".to_string()],
        vec!["--verify-installed".to_string(), "--no-nvcpl".to_string()],
        vec!["--uninstall".to_string()],
    ] {
        let cli = ofd_core::cli::parse_cli_args(&runtime_args, true);
        assert!(cli.unknown.is_empty(), "unexpected unknown in {runtime_args:?}");
        assert!(crate::validate_sfx_cli_guard(&cli).is_ok(), "unexpected guard rejection for {runtime_args:?}");
    }

    for conflicting_args in [
        vec!["--clean".to_string(), "--uninstall".to_string()],
        vec!["--verify-installed".to_string(), "--uninstall".to_string()],
        vec!["--verify".to_string(), "--uninstall".to_string()],
        vec!["--verify".to_string(), "--dry-run".to_string()],
        vec!["--nvpi".to_string(), "--no-nvpi".to_string()],
    ] {
        let cli = ofd_core::cli::parse_cli_args(&conflicting_args, true);
        assert!(crate::validate_sfx_cli_guard(&cli).is_err(), "expected conflict rejection for {conflicting_args:?}");
    }
}

#[test]
fn sfx_extracts_and_verifies_synthetic_7z_payload_and_cleans_up() {
    const TINY_7Z_ARCHIVE: &[u8] = &[
        0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C, 0x00, 0x04, 0xD0, 0xDA, 0x73, 0x72, 0x8E, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x21, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xF1, 0x1C, 0xF4, 0xE1,
        0x01, 0x00, 0x11, 0x68, 0x65, 0x6C, 0x6C, 0x6F, 0x2D, 0x6F, 0x66, 0x64, 0x6E, 0x65, 0x73, 0x74,
        0x65, 0x64, 0x2D, 0x6F, 0x6B, 0x00, 0x00, 0x00, 0x81, 0x33, 0x07, 0xAE, 0x0F, 0xCF, 0x5D, 0x2F,
        0x0C, 0x07, 0xC8, 0x43, 0x7F, 0x41, 0xB1, 0xFA, 0xFD, 0xE5, 0xC7, 0x7D, 0xE9, 0x6D, 0x3C, 0xF6,
        0x20, 0xA4, 0xC7, 0x0C, 0xB6, 0x2A, 0x50, 0x96, 0x8A, 0xC6, 0xCD, 0xC0, 0x22, 0x20, 0xDE, 0x38,
        0x39, 0x43, 0x96, 0x04, 0x27, 0x78, 0xBC, 0x0E, 0xD1, 0x9B, 0x83, 0xEA, 0x33, 0xE3, 0x95, 0xE6,
        0x17, 0x96, 0xD4, 0xA3, 0x6F, 0x36, 0x93, 0xC8, 0x7C, 0xE0, 0xB0, 0x39, 0xF3, 0x87, 0x21, 0x68,
        0x48, 0x7A, 0x22, 0xA2, 0xE0, 0xD2, 0xD0, 0x75, 0xDF, 0xD5, 0xFC, 0xC6, 0xED, 0x32, 0xDC, 0x96,
        0x27, 0x87, 0xE8, 0x39, 0x2C, 0x77, 0x09, 0x69, 0x39, 0x72, 0x42, 0x39, 0xFE, 0xA6, 0x77, 0x66,
        0x70, 0x06, 0xEF, 0xB7, 0x07, 0x09, 0x31, 0xD2, 0xCA, 0xEF, 0x83, 0x20, 0xB5, 0x3C, 0x17, 0x06,
        0x16, 0x01, 0x09, 0x78, 0x00, 0x07, 0x0B, 0x01, 0x00, 0x01, 0x23, 0x03, 0x01, 0x01, 0x05, 0x5D,
        0x00, 0x10, 0x00, 0x00, 0x0C, 0x80, 0x9A, 0x0A, 0x01, 0x5D, 0xFC, 0xB5, 0x19, 0x00, 0x00,
    ];

    let root = std::env::temp_dir().join("ofd_sfx_real_7z_test");
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let mut pe = vec![0u8; 512];
    pe[0] = b'M';
    pe[1] = b'Z';
    pe[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    pe[0x80..0x84].copy_from_slice(b"PE\0\0");
    pe[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    pe[0x94..0x96].copy_from_slice(&0x70u16.to_le_bytes());
    let sec = 0x80 + 24 + 0x70;
    pe[sec + 16..sec + 20].copy_from_slice(&256u32.to_le_bytes());
    pe[sec + 20..sec + 24].copy_from_slice(&256u32.to_le_bytes());

    let unpack_dir = root.join("NVIDIA").join("OpenFrankenDriver").join("621.40");
    let cfg = format!(
        ";!@OFD@!1\nversion=621.40\ninstall_dir={}\n;!@OFD_END@!\n",
        unpack_dir.display()
    );
    let exe_path = root.join("synthetic_sfx.exe");
    let mut blob = pe;
    blob.extend_from_slice(cfg.as_bytes());
    blob.extend_from_slice(TINY_7Z_ARCHIVE);
    fs::write(&exe_path, &blob).unwrap();

    let meta = inspect_sfx_exe(&exe_path).expect("inspect_sfx_exe failed");
    assert_eq!(meta.version, "621.40");
    assert_eq!(meta.archive_len, TINY_7Z_ARCHIVE.len() as u64);

    let file_cnt = verify_archive_headers(&exe_path, &meta).expect("verify_archive_headers failed");
    assert!(file_cnt >= 2, "expected >=2 entries, got {file_cnt}");

    let shared = UiShared::new();
    extract_archive(&exe_path, &meta, &shared).expect("extract_archive failed");
    assert_eq!(fs::read_to_string(unpack_dir.join("hello.txt")).unwrap(), "hello-ofd");
    assert_eq!(fs::read_to_string(unpack_dir.join("sub").join("nested.txt")).unwrap(), "nested-ok");
    assert_eq!(shared.bytes_done.load(Ordering::Relaxed), 18);

    cleanup_partial_unpack_dir(&unpack_dir);
    assert!(!unpack_dir.exists(), "unpack_dir must be cleaned up");
    assert!(!root.join("NVIDIA").exists(), "empty NVIDIA parent must be removed");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn parses_arp_uninstaller_command_lines() {
    assert_eq!(
        crate::parse_exe_path_from_cmd(r#""D:\Custom\OpenFrankenDriver\uninstaller.exe" --uninstall --silent"#),
        Some(PathBuf::from(r"D:\Custom\OpenFrankenDriver\uninstaller.exe"))
    );
    assert_eq!(
        crate::parse_exe_path_from_cmd(r"C:\Program Files\OpenFrankenDriver\uninstaller.exe --uninstall"),
        Some(PathBuf::from(r"C:\Program Files\OpenFrankenDriver\uninstaller.exe"))
    );
    assert_eq!(crate::parse_exe_path_from_cmd("   "), None);
}
