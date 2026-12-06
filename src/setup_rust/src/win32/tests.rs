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
