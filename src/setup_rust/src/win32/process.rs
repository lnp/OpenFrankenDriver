//! Child process execution (Job Object timeouts), Windows service control, and directory self-cleanup.

use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use ofd_core::logging::log_line;
use ofd_core::win_types::{from_wide, to_wide};

use super::ffi::*;
use super::{system_directory, tick_count};

static CMD_SEQ: AtomicU64 = AtomicU64::new(1);

pub(super) fn quote_win_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '"')) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            out.push_str(&"\\".repeat(backslashes * 2 + 1));
            out.push('"');
            backslashes = 0;
        } else {
            out.push_str(&"\\".repeat(backslashes));
            out.push(ch);
            backslashes = 0;
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

fn decode_console_bytes(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s).trim_matches('\0').to_string();
    }
    if bytes.len() >= 2 && bytes.len() % 2 == 0 && bytes.iter().skip(1).step_by(2).filter(|&&b| b == 0).count() > bytes.len() / 4 {
        let u16s: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return String::from_utf16_lossy(&u16s).trim_matches('\0').to_string();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    // Console apps redirected to a file (pnputil, certutil) on Russian Windows write ANSI (CP1251 = 0xC0..0xFF),
    // whereas pure console-mode apps write OEM (CP866 = 0x80..0xAF / 0xE0..0xEF). Detect CP1251 vs CP866 cleanly.
    let c_acp = bytes.iter().filter(|&&b| (0xC0..=0xFF).contains(&b)).count();
    let c_oem = bytes.iter().filter(|&&b| (0x80..=0xAF).contains(&b)).count();
    let cp = if c_acp >= c_oem { 0 /* CP_ACP */ } else { 1 /* CP_OEMCP */ };
    let needed = unsafe { MultiByteToWideChar(cp, 0, bytes.as_ptr(), bytes.len() as i32, std::ptr::null_mut(), 0) };
    if needed > 0 {
        let mut wbuf = vec![0u16; needed as usize];
        let written = unsafe { MultiByteToWideChar(cp, 0, bytes.as_ptr(), bytes.len() as i32, wbuf.as_mut_ptr(), needed) };
        if written > 0 {
            return String::from_utf16_lossy(&wbuf[..written as usize]);
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// Run an executable hidden (CREATE_NO_WINDOW) without pipe deadlock, with optional timeout and 1s tick callback.
/// Returns (exit_code, combined_output, timed_out).
pub fn run_hidden_timeout_with_ticks<F>(
    exe: &Path,
    args: &[&str],
    timeout_ms: u32,
    mut on_tick: F,
) -> Result<(i32, String, bool), String>
where
    F: FnMut(u64),
{
    log_line(&format!("RUN (timeout={}ms): {} {}", timeout_ms, exe.display(), args.join(" ")));

    let seq = CMD_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_out = std::env::temp_dir().join(format!("ofd_cmd_{}_{seq}.log", std::process::id()));
    let w_tmp = to_wide(&tmp_out.to_string_lossy());
    let w_nul = to_wide("NUL");

    let mut sa = SECURITY_ATTRIBUTES {
        n_length: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lp_security_descriptor: std::ptr::null_mut(),
        b_inherit_handle: 1,
    };

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 0x0000_0001;
    const FILE_SHARE_WRITE: u32 = 0x0000_0002;
    const CREATE_ALWAYS: u32 = 2;
    const OPEN_EXISTING: u32 = 3;
    const FILE_ATTRIBUTE_TEMPORARY: u32 = 0x0000_0100;
    const STARTF_USESTDHANDLES: u32 = 0x0000_0100;
    const WAIT_OBJECT_0: u32 = 0;

    let h_out = unsafe {
        CreateFileW(
            w_tmp.as_ptr(),
            GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &mut sa,
            CREATE_ALWAYS,
            FILE_ATTRIBUTE_TEMPORARY,
            std::ptr::null_mut(),
        )
    };
    let h_in = unsafe {
        CreateFileW(
            w_nul.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &mut sa,
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        )
    };
    let invalid = (-1isize) as HANDLE;

    let mut cmdline = quote_win_arg(&exe.to_string_lossy());
    for a in args {
        cmdline.push(' ');
        cmdline.push_str(&quote_win_arg(a));
    }
    let mut w_cmd = to_wide(&cmdline);

    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    if h_out != invalid {
        si.dw_flags = STARTF_USESTDHANDLES;
        si.h_std_input = if h_in != invalid { h_in } else { std::ptr::null_mut() };
        si.h_std_output = h_out;
        si.h_std_error = h_out;
    }

    let creation_flags = if timeout_ms > 0 {
        CREATE_NO_WINDOW | CREATE_SUSPENDED
    } else {
        CREATE_NO_WINDOW
    };
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        CreateProcessW(
            std::ptr::null(),
            w_cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            if h_out != invalid { 1 } else { 0 },
            creation_flags,
            std::ptr::null(),
            std::ptr::null(),
            &si,
            &mut pi,
        )
    };

    if h_out != invalid {
        unsafe { CloseHandle(h_out) };
    }
    if h_in != invalid {
        unsafe { CloseHandle(h_in) };
    }

    if ok == 0 {
        let _ = fs::remove_file(&tmp_out);
        return Err(format!("{} {}", crate::i18n::tr("Не удалось запустить", "Failed to launch"), exe.display()));
    }

    // Bind bounded commands to a Job Object while suspended so even fast-spawning child trees are captured.
    let h_job: HANDLE = if timeout_ms > 0 {
        #[repr(C)]
        struct JobBasicLimit {
            per_proc: i64,
            per_job: i64,
            limit_flags: u32,
            min_ws: usize,
            max_ws: usize,
            active_limit: u32,
            affinity: usize,
            prio: u32,
            sched: u32,
        }
        #[repr(C)]
        struct IoCounters {
            _vals: [u64; 6],
        }
        #[repr(C)]
        struct JobExtLimit {
            basic: JobBasicLimit,
            io: IoCounters,
            proc_mem: usize,
            job_mem: usize,
            peak_proc_mem: usize,
            peak_job_mem: usize,
        }
        const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if !job.is_null() {
                let mut info: JobExtLimit = std::mem::zeroed();
                info.basic.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let _ = SetInformationJobObject(
                    job,
                    JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                    &info as *const _ as *const c_void,
                    std::mem::size_of::<JobExtLimit>() as u32,
                );
                let _ = AssignProcessToJobObject(job, pi.h_process);
            }
            ResumeThread(pi.h_thread);
            job
        }
    } else {
        std::ptr::null_mut()
    };

    let start = tick_count();
    let mut timed_out = false;
    loop {
        let w = unsafe { WaitForSingleObject(pi.h_process, 500) };
        let elapsed = tick_count().saturating_sub(start);
        if w == WAIT_OBJECT_0 {
            break;
        }
        on_tick(elapsed);
        if timeout_ms > 0 && elapsed >= timeout_ms as u64 {
            log_line(&format!(
                "TIMEOUT ({}ms): terminating {} (PID {})",
                timeout_ms,
                exe.display(),
                pi.dw_process_id
            ));
            unsafe {
                if !h_job.is_null() {
                    TerminateJobObject(h_job, 0x102);
                }
                TerminateProcess(pi.h_process, 0x102);
                WaitForSingleObject(pi.h_process, 500);
            }
            timed_out = true;
            break;
        }
    }

    let mut raw_code = 0u32;
    unsafe {
        GetExitCodeProcess(pi.h_process, &mut raw_code);
        CloseHandle(pi.h_thread);
        CloseHandle(pi.h_process);
        if !h_job.is_null() {
            CloseHandle(h_job);
        }
    }

    let raw_bytes = fs::read(&tmp_out).unwrap_or_default();
    let _ = fs::remove_file(&tmp_out);
    let txt = decode_console_bytes(&raw_bytes);
    let code = if timed_out { -1 } else { raw_code as i32 };
    let trimmed = txt.trim();
    if trimmed.is_empty() {
        log_line(&format!("EXIT {code} (timed_out={timed_out}): {}", exe.display()));
    } else {
        let snippet: String = trimmed.chars().take(1800).collect();
        log_line(&format!("EXIT {code} (timed_out={timed_out}): {} | OUT: {snippet}", exe.display()));
    }
    Ok((code, txt, timed_out))
}

/// Run an executable hidden (CREATE_NO_WINDOW) with a timeout in milliseconds.
pub fn run_hidden_timeout(exe: &Path, args: &[&str], timeout_ms: u32) -> Result<(i32, String, bool), String> {
    run_hidden_timeout_with_ticks(exe, args, timeout_ms, |_| {})
}

/// Run an executable hidden (CREATE_NO_WINDOW) and capture (exit_code, combined_output).
#[allow(dead_code)]
pub fn run_hidden(exe: &Path, args: &[&str]) -> Result<(i32, String), String> {
    let (code, txt, _) = run_hidden_timeout_with_ticks(exe, args, 0, |_| {})?;
    Ok((code, txt))
}

pub fn stop_service(name: &str, timeout_ms: u64) {
    let w_name = to_wide(name);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return;
        }
        let svc = OpenServiceW(scm, w_name.as_ptr(), SERVICE_STOP | SERVICE_QUERY_STATUS);
        if !svc.is_null() {
            let query_state = || -> Option<u32> {
                let mut sp: SERVICE_STATUS_PROCESS = std::mem::zeroed();
                let mut needed = 0u32;
                if QueryServiceStatusEx(
                    svc,
                    SC_STATUS_PROCESS_INFO,
                    &mut sp as *mut _ as *mut u8,
                    std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
                    &mut needed,
                ) != 0
                {
                    Some(sp.dw_current_state)
                } else {
                    None
                }
            };

            if query_state() != Some(SERVICE_STOPPED) {
                let mut st: SERVICE_STATUS = std::mem::zeroed();
                let _ = ControlService(svc, SERVICE_CONTROL_STOP, &mut st);
                let start = GetTickCount64();
                loop {
                    match query_state() {
                        None | Some(SERVICE_STOPPED) => break,
                        Some(state) if GetTickCount64().saturating_sub(start) > timeout_ms => {
                            log_line(&format!("Warning: stop_service({name}) timed out after {timeout_ms}ms (state={state})"));
                            break;
                        }
                        _ => std::thread::sleep(std::time::Duration::from_millis(150)),
                    }
                }
            }
            CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
    }
}

pub fn start_service(name: &str, timeout_ms: u64) -> bool {
    let w_name = to_wide(name);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            log_line(&format!("Warning: start_service({name}) OpenSCManagerW failed (err={})", GetLastError()));
            return false;
        }
        let svc = OpenServiceW(scm, w_name.as_ptr(), SERVICE_START | SERVICE_QUERY_STATUS);
        let mut ok = false;
        let mut last_err = 0u32;
        if !svc.is_null() {
            let start = GetTickCount64();
            let mut started_req = false;
            loop {
                let mut sp: SERVICE_STATUS_PROCESS = std::mem::zeroed();
                let mut needed = 0u32;
                if QueryServiceStatusEx(
                    svc,
                    SC_STATUS_PROCESS_INFO,
                    &mut sp as *mut _ as *mut u8,
                    std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
                    &mut needed,
                ) != 0
                {
                    if sp.dw_current_state == SERVICE_RUNNING {
                        ok = true;
                        break;
                    }
                    // Wait out pending stop (e.g. NvpWatchdog 15s child teardown) before calling StartServiceW
                    if sp.dw_current_state != SERVICE_STOP_PENDING && !started_req {
                        if StartServiceW(svc, 0, std::ptr::null()) != 0 {
                            started_req = true;
                        } else {
                            let err = GetLastError();
                            last_err = err;
                            if err == ERROR_SERVICE_ALREADY_RUNNING {
                                ok = true;
                                break;
                            } else if err != ERROR_SERVICE_CANNOT_ACCEPT_CTRL {
                                log_line(&format!("Warning: StartServiceW({name}) failed err={err}"));
                                break;
                            }
                        }
                    }
                }
                if GetTickCount64().saturating_sub(start) > timeout_ms {
                    log_line(&format!("Warning: start_service({name}) timed out after {timeout_ms}ms (last_err={last_err})"));
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            CloseServiceHandle(svc);
        } else {
            log_line(&format!("Warning: OpenServiceW({name}) failed (err={})", GetLastError()));
        }
        CloseServiceHandle(scm);
        ok
    }
}

/// Read-only check whether a Windows service is currently in SERVICE_RUNNING state.
pub fn is_service_running(name: &str) -> bool {
    let w_svc = to_wide(name);
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return false;
        }
        let svc = OpenServiceW(scm, w_svc.as_ptr(), SERVICE_QUERY_STATUS);
        let mut running = false;
        if !svc.is_null() {
            let mut sp: SERVICE_STATUS_PROCESS = std::mem::zeroed();
            let mut needed = 0u32;
            if QueryServiceStatusEx(
                svc,
                SC_STATUS_PROCESS_INFO,
                &mut sp as *mut SERVICE_STATUS_PROCESS as *mut u8,
                std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32,
                &mut needed,
            ) != 0
            {
                running = sp.dw_current_state == SERVICE_RUNNING;
            }
            CloseServiceHandle(svc);
        }
        CloseServiceHandle(scm);
        running
    }
}

pub fn terminate_processes_by_name(exe_name: &str) {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap.is_null() || snap as isize == -1 {
            return;
        }
        let mut pe: PROCESSENTRY32W = std::mem::zeroed();
        pe.dw_size = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut pe) != 0 {
            loop {
                let name = from_wide(&pe.sz_exe_file);
                if name.eq_ignore_ascii_case(exe_name) {
                    let hp = OpenProcess(PROCESS_TERMINATE, 0, pe.th32_process_id);
                    if !hp.is_null() {
                        TerminateProcess(hp, 0);
                        CloseHandle(hp);
                    }
                }
                if Process32NextW(snap, &mut pe) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
}

/// Best-effort immediate removal of everything inside `dir` (except locked running EXE),
/// then schedule delayed `cmd.exe /d /s /c` deletion of the remaining directory with CWD safely in `System32`.
pub fn schedule_dir_self_cleanup(dir: &Path, remove_empty_parent: bool) {
    use std::os::windows::process::CommandExt;

    let sys32 = system_directory();
    let _ = std::env::set_current_dir(&sys32);

    if let Ok(entries) = fs::read_dir(dir) {
        for ent in entries.flatten() {
            let p = ent.path();
            if p.is_dir() {
                let _ = fs::remove_dir_all(&p);
            } else {
                let _ = fs::remove_file(&p);
            }
        }
    }

    let cmd = sys32.join("cmd.exe");
    let mut command = std::process::Command::new(cmd);
    command
        .current_dir(&sys32)
        .env("OFD_CLEANUP_DIR", dir)
        .creation_flags(CREATE_NO_WINDOW);
    let raw = if remove_empty_parent {
        if let Some(parent) = dir.parent() {
            command.env("OFD_CLEANUP_PARENT", parent);
            r#"/d /s /c "ping -n 3 127.0.0.1 >nul & rmdir /s /q "%OFD_CLEANUP_DIR%" 2>nul & rmdir "%OFD_CLEANUP_PARENT%" 2>nul""#
        } else {
            r#"/d /s /c "ping -n 3 127.0.0.1 >nul & rmdir /s /q "%OFD_CLEANUP_DIR%" 2>nul""#
        }
    } else {
        r#"/d /s /c "ping -n 3 127.0.0.1 >nul & rmdir /s /q "%OFD_CLEANUP_DIR%" 2>nul""#
    };
    let _ = command.raw_arg(raw).spawn();
}

/// Immediately delete unlocked files/subdirs in `dir` and queue remaining locked entries
/// (bottom-up: files -> subdirs -> `dir` -> empty parent) for deletion on next Windows boot via `MoveFileExW`.
/// Use this before calling `reboot_system_now()` so OS shutdown cannot kill a delayed `cmd.exe` cleanup.
pub fn schedule_dir_delete_on_reboot(dir: &Path, remove_empty_parent: bool) {
    let sys32 = system_directory();
    let _ = std::env::set_current_dir(&sys32);

    fn walk_bottom_up(cur: &Path) {
        if let Ok(entries) = fs::read_dir(cur) {
            for ent in entries.flatten() {
                let p = ent.path();
                if let Ok(meta) = fs::metadata(&p) {
                    let mut perms = meta.permissions();
                    if perms.readonly() {
                        perms.set_readonly(false);
                        let _ = fs::set_permissions(&p, perms);
                    }
                }
                if p.is_dir() {
                    walk_bottom_up(&p);
                } else if fs::remove_file(&p).is_err() {
                    let w = to_wide(&p.to_string_lossy());
                    unsafe {
                        let _ = MoveFileExW(w.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
                    }
                }
            }
        }
        if fs::remove_dir(cur).is_err() {
            let w = to_wide(&cur.to_string_lossy());
            unsafe {
                let _ = MoveFileExW(w.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
            }
        }
    }

    if dir.is_dir() {
        walk_bottom_up(dir);
    }

    if remove_empty_parent {
        if let Some(parent) = dir.parent() {
            let only_target = fs::read_dir(parent)
                .map(|it| {
                    it.flatten().all(|e| {
                        e.path()
                            .file_name()
                            .and_then(|n| n.to_str())
                            .zip(dir.file_name().and_then(|n| n.to_str()))
                            .map(|(a, b)| a.eq_ignore_ascii_case(b))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if only_target && fs::remove_dir(parent).is_err() {
                let w = to_wide(&parent.to_string_lossy());
                unsafe {
                    let _ = MoveFileExW(w.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
                }
            }
        }
    }
}
