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
    let err = import_cert_to_machine_store("Root", Path::new(r"C:\__ofd_nonexistent_cert__.cer"))
        .expect_err("missing .cer must return Err");
    assert!(err.contains("X.509"), "{err}");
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

    assert_eq!(evaluate_active_nvidia_display_state(&[nv_ok.clone()]), (true, Some("621.47".to_string())));
    assert_eq!(evaluate_active_nvidia_display_state(&[nv_ok.clone(), nv_ok.clone()]), (true, Some("621.47".to_string())));
    assert_eq!(evaluate_active_nvidia_display_state(&[nv_ok.clone(), msbda_ok]), (false, None));
    assert_eq!(evaluate_active_nvidia_display_state(&[nv_ok, disabled_gpu]), (true, Some("621.47".to_string())));
}
