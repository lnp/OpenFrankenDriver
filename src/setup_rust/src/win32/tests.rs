use std::fs;
use std::sync::Mutex;

use super::process::quote_win_arg;
use super::*;

#[test]
fn quotes_windows_cmdline_args() {
    assert_eq!(quote_win_arg("simple"), "simple");
    assert_eq!(quote_win_arg(r"C:\Program Files\Test"), r#""C:\Program Files\Test""#);
    assert_eq!(quote_win_arg(r#"say "hi""#), r#""say \"hi\"""#);
}

#[test]
fn live_log_buffer_captures_immediately() {
    reset_session_log(&["HDR_TEST".to_string()]);
    log_line("MID_STEP_LINE");
    let txt = get_live_log_text();
    assert!(txt.contains("HDR_TEST"));
    assert!(txt.contains("MID_STEP_LINE"));
}

#[test]
fn dir_self_cleanup_removes_nested_dir_even_when_cwd_inside() {
    static CWD_GUARD: Mutex<()> = Mutex::new(());
    let _cwd_lock = CWD_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let orig_cwd = std::env::current_dir().ok();
    let parent = std::env::temp_dir().join(format!("ofd cleanup & space {}", std::process::id()));
    let target = parent.join("621.40");
    let nested = target.join("Display.Driver");
    let _ = fs::remove_dir_all(&parent);
    fs::create_dir_all(&nested).expect("mkdir nested");
    fs::write(nested.join("dummy.inf"), b"ok").expect("write dummy");

    // Reproduce sfx_stub launching setup.exe with CWD inside the directory to be deleted
    std::env::set_current_dir(&target).expect("set cwd inside target");
    schedule_dir_self_cleanup(&target, true);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
    while parent.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if let Some(orig) = orig_cwd {
        let _ = std::env::set_current_dir(orig);
    }
    let still_there = target.exists() || parent.exists();
    let _ = fs::remove_dir_all(&parent);
    assert!(!still_there, "expected target and empty parent to be deleted cleanly");

    // Verify `.ofd_sfx_unpack` marker is deleted cleanly when all siblings are gone
    let parent2 = std::env::temp_dir().join(format!("ofd_marker_cleanup_{}", std::process::id()));
    let target2 = parent2.join("621.47");
    let _ = fs::remove_dir_all(&parent2);
    fs::create_dir_all(&target2).unwrap();
    fs::write(target2.join(".ofd_sfx_unpack"), b"1\n").unwrap();
    fs::write(target2.join("sibling.tmp"), b"sib").unwrap();
    schedule_dir_self_cleanup(&target2, true);
    let deadline2 = std::time::Instant::now() + std::time::Duration::from_secs(6);
    while parent2.exists() && std::time::Instant::now() < deadline2 {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let rem2 = parent2.exists();
    let _ = fs::remove_dir_all(&parent2);
    assert!(!rem2, "expected marker-last cleanup to remove marker and parent when unlocked");

    // Verify `.ofd_sfx_unpack` stays on disk if a sibling file is still locked (cannot be wiped before sibling unlocks)
    let parent3 = std::env::temp_dir().join(format!("ofd_marker_locked_{}", std::process::id()));
    let target3 = parent3.join("621.47");
    let _ = fs::remove_dir_all(&parent3);
    fs::create_dir_all(&target3).unwrap();
    fs::write(target3.join(".ofd_sfx_unpack"), b"1\n").unwrap();
    let lock_path = target3.join("locked.tmp");
    let lock_handle = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .share_mode(0) // Exclusive lock so cmd.exe cannot delete locked.tmp until handle drops
            .open(&lock_path)
            .unwrap()
    };
    schedule_dir_self_cleanup(&target3, true);
    std::thread::sleep(std::time::Duration::from_millis(1600));
    let marker_while_locked = target3.join(".ofd_sfx_unpack").is_file();
    drop(lock_handle);
    let deadline3 = std::time::Instant::now() + std::time::Duration::from_secs(7);
    while parent3.exists() && std::time::Instant::now() < deadline3 {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let rem3 = parent3.exists();
    let _ = fs::remove_dir_all(&parent3);
    assert!(marker_while_locked, "marker .ofd_sfx_unpack must remain while sibling file is still locked");
    assert!(!rem3, "expected target3 + marker to finish cleanup once sibling unlocks");
}

#[test]
fn timeout_kills_child_process_tree_via_job_object() {
    let cmd = system_directory().join("cmd.exe");
    let t0 = std::time::Instant::now();
    let res = run_hidden_timeout(&cmd, &["/d", "/c", "ping -n 30 127.0.0.1 >nul"], 450)
        .expect("spawn cmd.exe");
    let elapsed = t0.elapsed();
    assert!(res.2, "expected timed_out=true");
    assert!(elapsed.as_secs_f32() < 4.0, "timeout cleanup took too long: {:?}", elapsed);
}

#[test]
fn reg_read_string_checked_distinguishes_missing_and_valid() {
    let missing = reg_read_string_checked(
        r"HKLM\SOFTWARE\OpenFrankenDriver_DefinitelyMissing_TestKey",
        "MissingVal",
        RegView::Native64,
    );
    assert_eq!(missing, Ok(None));

    let path_val = reg_read_string_checked(
        r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        "Path",
        RegView::Native64,
    )
    .expect("System PATH read should not error")
    .expect("System PATH value should exist");
    assert!(!path_val.trim().is_empty());

    assert_eq!(reg_read_string_checked("ПриветМир\\Key", "Val", RegView::Native64), Err(-1));
}

#[test]
fn devinstall_params_w_matches_win64_abi_size() {
    if cfg!(target_pointer_width = "64") {
        assert_eq!(std::mem::size_of::<super::ffi::SP_DEVINSTALL_PARAMS_W>(), 584);
    }
}

#[test]
fn native_cert_store_error_and_missing_store_delete_are_safe() {
    assert_eq!(delete_cert_from_machine_store("NonExistentStore_OFD_Test", "AABBCC"), Ok(0));
    assert_eq!(delete_cert_from_machine_store("Root", "   "), Ok(0));
    let err = import_cert_to_machine_store("Root", Path::new(r"C:\__ofd_nonexistent_cert__.cer"), None)
        .expect_err("missing .cer must return Err");
    assert!(err.contains("X.509"), "{err}");

    const DUMMY_CER: &[u8] = &[
        0x30, 0x82, 0x01, 0x9F, 0x30, 0x82, 0x01, 0x08, 0xA0, 0x03, 0x02, 0x01, 0x02, 0x02, 0x08, 0x20,
        0xBC, 0x4E, 0x0F, 0xE7, 0x21, 0x52, 0xA7, 0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7,
        0x0D, 0x01, 0x01, 0x0B, 0x05, 0x00, 0x30, 0x12, 0x31, 0x10, 0x30, 0x0E, 0x06, 0x03, 0x55, 0x04,
        0x03, 0x13, 0x07, 0x4F, 0x46, 0x44, 0x54, 0x65, 0x73, 0x74, 0x30, 0x1E, 0x17, 0x0D, 0x32, 0x36,
        0x31, 0x32, 0x30, 0x39, 0x31, 0x34, 0x33, 0x35, 0x31, 0x35, 0x5A, 0x17, 0x0D, 0x32, 0x37, 0x31,
        0x32, 0x31, 0x30, 0x31, 0x34, 0x33, 0x35, 0x31, 0x35, 0x5A, 0x30, 0x12, 0x31, 0x10, 0x30, 0x0E,
        0x06, 0x03, 0x55, 0x04, 0x03, 0x13, 0x07, 0x4F, 0x46, 0x44, 0x54, 0x65, 0x73, 0x74, 0x30, 0x81,
        0x9F, 0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01, 0x05, 0x00,
        0x03, 0x81, 0x8D, 0x00, 0x30, 0x81, 0x89, 0x02, 0x81, 0x81, 0x00, 0xBE, 0x29, 0x41, 0x5B, 0xAA,
        0x53, 0x53, 0xFC, 0xA0, 0x17, 0x24, 0x6B, 0xB7, 0xB4, 0x65, 0xE2, 0x09, 0xDE, 0xC4, 0x18, 0x32,
        0x4A, 0xAC, 0x5F, 0xCB, 0xE9, 0x40, 0x90, 0xFA, 0xEE, 0x54, 0x55, 0x41, 0x38, 0x55, 0x11, 0x42,
        0xB3, 0xF1, 0x54, 0x0D, 0x21, 0x0F, 0x35, 0x2B, 0x5E, 0xC7, 0x38, 0x3A, 0x47, 0x10, 0xA1, 0xD7,
        0x3E, 0x92, 0x4C, 0x0B, 0x39, 0x10, 0x46, 0x9C, 0x86, 0xA2, 0xEE, 0x0B, 0xC2, 0x93, 0x9B, 0x46,
        0xF1, 0x2F, 0x32, 0x76, 0xC9, 0xA3, 0x83, 0x7D, 0x79, 0x19, 0xCB, 0x0F, 0x4B, 0xC6, 0x6D, 0x9D,
        0xCA, 0x42, 0x18, 0xD8, 0xAC, 0x8A, 0x5E, 0xB3, 0x2B, 0x83, 0x20, 0xB7, 0x11, 0xDB, 0x4F, 0x01,
        0x78, 0x1F, 0x3B, 0x26, 0xA4, 0x6C, 0x17, 0x0A, 0x3F, 0x8C, 0xD8, 0xD1, 0x28, 0x07, 0x91, 0x66,
        0xB4, 0xF9, 0x39, 0xD1, 0xB2, 0xAC, 0xC6, 0x1C, 0x32, 0x49, 0x15, 0x02, 0x03, 0x01, 0x00, 0x01,
        0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B, 0x05, 0x00, 0x03,
        0x81, 0x81, 0x00, 0x90, 0xB9, 0x8C, 0x34, 0x39, 0x05, 0xF1, 0x54, 0xAC, 0xD0, 0x6D, 0x7C, 0x61,
        0x6A, 0x9C, 0xE6, 0x89, 0x4E, 0x9C, 0x45, 0x5F, 0x1B, 0x9E, 0x7B, 0x44, 0x34, 0x2F, 0x41, 0xC5,
        0x58, 0xA7, 0x88, 0xD4, 0xD5, 0x0B, 0x87, 0x86, 0xC5, 0x1D, 0x15, 0xB1, 0x0D, 0x4B, 0x38, 0x25,
        0xE9, 0x5E, 0x2F, 0x2A, 0xDE, 0xA3, 0xAF, 0x4E, 0x07, 0xE2, 0xDB, 0x39, 0xE2, 0xB7, 0x25, 0x21,
        0x21, 0xCC, 0xBF, 0x74, 0x2D, 0x38, 0x25, 0xB4, 0xD2, 0xDA, 0x6B, 0xD2, 0x9E, 0x5D, 0xE4, 0xD6,
        0x00, 0x39, 0x4A, 0xAC, 0xFD, 0xD7, 0x2A, 0x06, 0x37, 0x7D, 0xE7, 0x19, 0xF3, 0x65, 0xBA, 0x63,
        0x82, 0x76, 0xF2, 0x2B, 0x8F, 0x9B, 0x17, 0x65, 0xB6, 0xB4, 0x17, 0xF4, 0x52, 0x7A, 0x1D, 0x7F,
        0x17, 0x6F, 0x76, 0xCF, 0xB4, 0xE7, 0x41, 0x08, 0xCE, 0xFB, 0xB2, 0x3E, 0x77, 0xB4, 0x5D, 0xC3,
        0xBE, 0x63, 0xD4,
    ];
    let tmp_cer = std::env::temp_dir().join(format!("ofd_toctou_test_{}.cer", std::process::id()));
    std::fs::write(&tmp_cer, DUMMY_CER).unwrap();
    let toctou_err = import_cert_to_machine_store(
        "Root",
        &tmp_cer,
        Some("0000000000000000000000000000000000000000"),
    )
    .expect_err("mismatched thumbprint must fail before opening LocalMachine\\Root");
    let _ = std::fs::remove_file(&tmp_cer);
    assert!(
        toctou_err.contains("TOCTOU mismatch") && toctou_err.contains("447ACDF4CF4DF759981B5F8637C260F8961B60FF"),
        "{toctou_err}"
    );
}

#[test]
fn multi_gpu_active_nvidia_display_state_requires_all_healthy_gpus_bound() {
    use super::devnode::{ActiveDisplayProbe, evaluate_active_nvidia_display_state};

    let nv_ok = ActiveDisplayProbe {
        is_display_gpu: true,
        is_display_class: true,
        driver_key_empty: false,
        healthy_prob0: true,
        inf_path_lower: "oem3.inf".to_string(),
        provider_lower: "nvidia".to_string(),
        driver_version: Some("621.47".to_string()),
    };
    let msbda_ok = ActiveDisplayProbe {
        is_display_gpu: true,
        is_display_class: true,
        driver_key_empty: false,
        healthy_prob0: true,
        inf_path_lower: "display.inf".to_string(),
        provider_lower: "microsoft".to_string(),
        driver_version: None,
    };
    let disabled_gpu = ActiveDisplayProbe {
        is_display_gpu: true,
        is_display_class: true,
        driver_key_empty: true,
        healthy_prob0: false,
        inf_path_lower: String::new(),
        provider_lower: String::new(),
        driver_version: None,
    };

    let nv_old_branch = ActiveDisplayProbe {
        is_display_gpu: true,
        is_display_class: true,
        driver_key_empty: false,
        healthy_prob0: true,
        inf_path_lower: "oem2.inf".to_string(),
        provider_lower: "nvidia".to_string(),
        driver_version: Some("474.89".to_string()),
    };

    assert_eq!(evaluate_active_nvidia_display_state(&[nv_ok.clone()]), (true, vec!["621.47".to_string()]));
    assert_eq!(
        evaluate_active_nvidia_display_state(&[nv_ok.clone(), nv_ok.clone()]),
        (true, vec!["621.47".to_string()])
    );
    assert_eq!(
        evaluate_active_nvidia_display_state(&[nv_old_branch.clone(), nv_ok.clone()]),
        (true, vec!["474.89".to_string(), "621.47".to_string()])
    );
    assert_eq!(evaluate_active_nvidia_display_state(&[nv_ok.clone(), msbda_ok]), (false, Vec::new()));
    assert_eq!(evaluate_active_nvidia_display_state(&[nv_ok, disabled_gpu]), (true, vec!["621.47".to_string()]));
    let _ = nv_old_branch;
}
