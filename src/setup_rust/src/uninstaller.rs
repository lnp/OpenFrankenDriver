//! Complete driver & OpenFrankenDriver removal (Win32 NVCPL, PhysX, INF, caches, ARP, self-cleanup).

use crate::i18n::tr;
use crate::physx_manifest;
use crate::sys_ops::{ARP_KEY_PATH, LiveWin32Ops, SystemOps};
use crate::win32::{self, RegView};

pub fn run_uninstall<F>(on_progress: F) -> Result<bool, String>
where
    F: FnMut(u32, &str),
{
    run_uninstall_with_ops(&LiveWin32Ops, on_progress)
}

pub fn run_uninstall_with_ops<F>(ops: &dyn SystemOps, mut on_progress: F) -> Result<bool, String>
where
    F: FnMut(u32, &str),
{
    let mut reboot_required = false;
    let sys32 = ops.system_directory();
    let windows_inf_dir = ops.windows_inf_dir();

    ops.log_line("=== Starting OpenFrankenDriver Uninstall ===");
    let pkg_dir = ops.program_files_64().join("OpenFrankenDriver");
    let pkg_meta_path = pkg_dir.join("package_meta.json");
    let exe_pkg_meta = ops
        .current_exe_path()
        .and_then(|p| p.parent().map(|d| d.join("Showcase").join("package_meta.json")));
    let chosen_meta_path = if ops.path_is_file(&pkg_meta_path) {
        Some(pkg_meta_path)
    } else {
        exe_pkg_meta.filter(|p| ops.path_is_file(p))
    };
    let pkg_meta = if let Some(ref mp) = chosen_meta_path {
        match ops
            .read_to_string(mp)
            .and_then(|txt| crate::gpu::parse_package_meta_json_str(&txt, &mp.display().to_string()))
        {
            Ok(m) => m,
            Err(e) => {
                ops.log_line(&format!("WARNING: {e}; using compiled PackageMeta defaults."));
                crate::gpu::PackageMeta::default()
            }
        }
    } else {
        crate::gpu::PackageMeta::default()
    };

    // 1. Stop processes & container service
    on_progress(15, tr("[1/5] Остановка служб и Панели управления NVIDIA...", "[1/5] Stopping services and NVIDIA Control Panel..."));
    crate::installer::cleanup::stop_nv_cpl_and_container_services(ops);

    // 2. Remove Win32 Control Panel Client + shortcuts + registry
    on_progress(30, tr("[2/5] Удаление классической Панели управления NVIDIA...", "[2/5] Removing classic NVIDIA Control Panel..."));
    remove_win32_nvcpl_with_ops(ops, &pkg_meta.nvcpl_reg_startup_flags);

    // 3. Remove PhysX (files, x86/x64 registry, PATH)
    on_progress(50, tr("[3/5] Удаление NVIDIA PhysX...", "[3/5] Removing NVIDIA PhysX..."));
    physx_manifest::uninstall_with_ops(ops, None);

    // 4. Uninstall all NVIDIA Display, HDAudio & PPC OEM drivers via pnputil (with 120s timeout guard)
    on_progress(75, tr("[4/5] Удаление драйверов из DriverStore (pnputil)...", "[4/5] Removing drivers from DriverStore (pnputil)..."));
    let pnputil = sys32.join("pnputil.exe");
    let oems = ops.find_nvidia_oem_infs(&windows_inf_dir, &pkg_meta.inf_markers_all);
    let mut failed_oems = Vec::new();
    for oem in oems {
        match ops.run_hidden_timeout(&pnputil, &["/delete-driver", &oem, "/uninstall", "/force"], 120_000) {
            Ok((3010, _, false)) => reboot_required = true,
            Ok((_, _, true)) => {
                if ops.path_is_file(&windows_inf_dir.join(&oem)) {
                    ops.log_line(&format!("Warning: pnputil /delete-driver {oem} timed out 120s"));
                    failed_oems.push(format!("{oem} (timeout 120s)"));
                } else {
                    ops.log_line(&format!("pnputil /delete-driver {oem} timed out 120s, but {oem} is already gone."));
                }
            }
            Ok((rc, out, false)) if rc != 0 => {
                if rc == 5 || ops.path_is_file(&windows_inf_dir.join(&oem)) {
                    ops.log_line(&format!("Warning: pnputil /delete-driver {oem} exited {rc}: {}", out.trim()));
                    failed_oems.push(format!("{oem} (rc={rc})"));
                } else {
                    ops.log_line(&format!("pnputil /delete-driver {oem} exited {rc}, and {oem} is no longer present."));
                }
            }
            Err(e) => {
                ops.log_line(&format!("Warning: pnputil /delete-driver {oem}: {e}"));
                failed_oems.push(format!("{oem} ({e})"));
            }
            _ => {}
        }
    }
    let _ = ops.remove_phantom_nvidia_devices();

    if !failed_oems.is_empty() {
        let msg = format!(
            "{}: {}",
            tr("Не удалось удалить некоторые OEM-пакеты драйвера", "Failed to remove one or more driver OEM packages"),
            failed_oems.join(", ")
        );
        ops.log_line(&format!("=== Uninstall Failed: {msg} ==="));
        return Err(msg);
    }

    // 5. Clear NGXCore, plugin flags, caches, leftover ProgramData/registry keys, and ARP entry
    on_progress(92, tr("[5/5] Очистка реестра, кэшей шейдеров и записи удаления...", "[5/5] Cleaning registry, shader caches, and ARP entry..."));
    for plugin_key in &pkg_meta.disable_load_services {
        ops.reg_delete_value(plugin_key, "DisableLoad", RegView::Native64);
    }
    crate::installer::cleanup::cleanup_nvidia_driver_registry(ops, false);
    crate::installer::cleanup::cleanup_nvidia_uninstall_leftovers(ops);

    // Restore Windows Update driver policy ONLY if OpenFrankenDriver applied it
    if ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64) == Some(1) {
        crate::installer::restore_wu_driver_policy_with_ops(ops);
    }
    if let Some(thumb) = ops.reg_read_string(ARP_KEY_PATH, "CertThumbprint", RegView::Native64) {
        let thumb = thumb.trim();
        if !thumb.is_empty() {
            let certutil = sys32.join("certutil.exe");
            for store in ["Root", "CA", "TrustedPublisher"] {
                let _ = ops.run_hidden_timeout(&certutil, &["-delstore", store, thumb], 15_000);
            }
            ops.log_line(&format!("Removed OpenFrankenDriver certificate {thumb} from Root/CA/TrustedPublisher."));
        }
    }
    ops.reg_delete_tree(ARP_KEY_PATH, RegView::Native64);

    let app_dir = ops.program_files_64().join(ofd_core::constants::APP_DIR_NAME);
    if let Some(cur) = ops.current_exe_path() {
        if !is_same_or_subpath(&cur, &app_dir) {
            let _ = ops.remove_dir_all(&app_dir);
        }
    }

    let la = ops.sh_folder_path(win32::CSIDL_LOCAL_APPDATA);
    let ra = ops.sh_folder_path(win32::CSIDL_APPDATA);
    crate::installer::cleanup::cleanup_shader_caches(ops, la.as_deref(), ra.as_deref(), true);

    on_progress(100, tr("Удаление завершено.", "Uninstallation complete."));
    ops.log_line("=== Uninstall Complete ===");
    Ok(reboot_required)
}

fn remove_win32_nvcpl_with_ops(ops: &dyn SystemOps, startup_flags: &[String]) {
    for csidl in [win32::CSIDL_COMMON_DESKTOPDIRECTORY, win32::CSIDL_DESKTOPDIRECTORY] {
        if let Some(d) = ops.sh_folder_path(csidl) {
            ops.remove_matching_shortcuts(&d);
        }
    }
    for csidl in [win32::CSIDL_COMMON_PROGRAMS, win32::CSIDL_PROGRAMS] {
        if let Some(p) = ops.sh_folder_path(csidl) {
            let nv = p.join("NVIDIA Corporation");
            ops.remove_matching_shortcuts(&nv);
            let _ = ops.remove_dir(&nv);
        }
    }

    let nv_root = ops.program_files_64().join("NVIDIA Corporation");
    for sub in ["Control Panel Client", "Profile Inspector"] {
        let dir = nv_root.join(sub);
        if ops.path_is_dir(&dir) {
            let _ = ops.remove_dir_all(&dir);
        }
    }
    let _ = ops.remove_dir(&nv_root);

    ops.reg_delete_tree(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\nvcplui.exe",
        RegView::Native64,
    );
    ops.reg_delete_tree(
        r"HKLM\SOFTWARE\Classes\DesktopBackground\Shell\NvControlPanel",
        RegView::Native64,
    );
    ops.reg_delete_value(
        r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\NVTweak",
        "EnableNvcplUIOnDCH",
        RegView::Native64,
    );
    ops.reg_delete_value(
        r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NVTweak",
        "EnableNvcplUIOnDCH",
        RegView::Native64,
    );
    for flag in startup_flags {
        ops.reg_delete_tree(
            &format!(r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\{flag}"),
            RegView::Native64,
        );
    }
    ops.sh_notify_assoc_changed();
}

fn is_same_or_subpath(candidate: &std::path::Path, base: &std::path::Path) -> bool {
    let cur_low = candidate
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    let base_low = base
        .to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    cur_low == base_low || cur_low.starts_with(&format!("{base_low}\\"))
}

/// When uninstaller.exe runs from `Program Files\OpenFrankenDriver`, remove it cleanly on exit (or reboot).
pub fn schedule_self_cleanup_if_installed(on_reboot: bool) {
    let app_dir = win32::program_files_64().join("OpenFrankenDriver");
    if let Ok(cur) = std::env::current_exe() {
        if is_same_or_subpath(&cur, &app_dir) && app_dir.is_dir() {
            if on_reboot {
                win32::schedule_dir_delete_on_reboot(&app_dir, false);
            } else {
                win32::schedule_dir_self_cleanup(&app_dir, false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys_ops::VirtualOps;
    use std::path::Path;

    #[test]
    fn partial_oem_failure_preserves_arp_wu_policy_and_app_dir() {
        let ops = VirtualOps::new_empty();
        ops.nv_oem_infs.borrow_mut().extend(["oem10.inf".to_string(), "oem11.inf".to_string()]);
        ops.reg.borrow_mut().insert(
            (ARP_KEY_PATH.to_ascii_lowercase(), "blockwuapplied".to_string(), "64"),
            crate::sys_ops::RegVal::Dword(1),
        );
        ops.reg.borrow_mut().insert(
            (r"hklm\software\policies\microsoft\windows\windowsupdate".to_string(), "excludewudriversinqualityupdate".to_string(), "64"),
            crate::sys_ops::RegVal::Dword(1),
        );
        ops.seed_file(Path::new(r"C:\Program Files\OpenFrankenDriver\uninstaller.exe"), b"MZ");
        *ops.cmd_hook.borrow_mut() = Box::new(|_exe, args, _v| {
            if args.iter().any(|a| *a == "oem11.inf") {
                return Ok((5, "Access denied".to_string(), false));
            }
            Ok((0, String::new(), false))
        });

        let err = run_uninstall_with_ops(&ops, |_, _| {}).expect_err("expected failure on oem11.inf");
        assert!(err.contains("oem11.inf"), "err={err}");
        assert_eq!(ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64), Some(1));
        assert!(ops.path_is_file(Path::new(r"C:\Program Files\OpenFrankenDriver\uninstaller.exe")));
    }

    #[test]
    fn full_uninstall_cleans_oems_plugins_wu_snapshot_and_app_dir() {
        let ops = VirtualOps::new_empty();
        ops.nv_oem_infs.borrow_mut().push("oem10.inf".to_string());
        ops.reg.borrow_mut().insert(
            (ARP_KEY_PATH.to_ascii_lowercase(), "blockwuapplied".to_string(), "64"),
            crate::sys_ops::RegVal::Dword(1),
        );
        ops.reg.borrow_mut().insert(
            (ARP_KEY_PATH.to_ascii_lowercase(), "prevexcludewudrivers".to_string(), "64"),
            crate::sys_ops::RegVal::Dword(u32::MAX),
        );
        ops.reg.borrow_mut().insert(
            (ARP_KEY_PATH.to_ascii_lowercase(), "prevsearchorderconfig".to_string(), "64"),
            crate::sys_ops::RegVal::Dword(1),
        );
        ops.reg.borrow_mut().insert(
            (r"hklm\system\currentcontrolset\services\nvdisplay.containerlocalsystem\parameters\localsystem\_displaydriverras".to_string(), "disableload".to_string(), "64"),
            crate::sys_ops::RegVal::Dword(1),
        );
        ops.seed_file(Path::new(r"C:\Program Files\OpenFrankenDriver\uninstaller.exe"), b"MZ");
        ops.seed_file(
            Path::new(r"C:\Program Files\OpenFrankenDriver\package_meta.json"),
            br#"{"driver_version":"625.10","nvcpl_reg_startup_flags":["VirtualCustomStartupFlag"]}"#,
        );
        ops.reg_set_dword(
            r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\VirtualCustomStartupFlag",
            "",
            1,
            RegView::Native64,
        ).unwrap();

        let reboot = run_uninstall_with_ops(&ops, |_, _| {}).expect("uninstall should succeed");
        assert!(!reboot);
        assert!(!ops.reg_key_exists(
            r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\VirtualCustomStartupFlag",
            RegView::Native64
        ));
        assert!(!ops.reg_key_exists(ARP_KEY_PATH, RegView::Native64));
        assert!(!ops.reg_key_exists(
            r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem\Parameters\LocalSystem\_DisplayDriverRAS",
            RegView::Native64
        ));
        assert!(!ops.path_is_file(Path::new(r"C:\Program Files\OpenFrankenDriver\uninstaller.exe")));
        assert_eq!(
            ops.reg_read_dword(r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching", "SearchOrderConfig", RegView::Native64),
            Some(1)
        );
    }

    #[test]
    fn full_uninstall_cleans_programdata_registry_empty_roots_and_preserves_cuda() {
        let ops = VirtualOps::new_empty();
        // Seed driver-only leftovers found in TestWin10 audit
        ops.seed_file(Path::new(r"C:\ProgramData\NVIDIA\NVDisplay.ContainerLocalSystem.log"), b"log");
        ops.seed_file(Path::new(r"C:\ProgramData\NVIDIA\NGX\models\nvngx_config.txt"), b"cfg");
        ops.seed_file(Path::new(r"C:\ProgramData\NVIDIA Corporation\Drs\nvdrsdb0.bin"), b"drs");
        ops.seed_file(Path::new(r"C:\ProgramData\NVIDIA Corporation\GameSessionTelemetry\telemetryPlugin_1120.log"), b"");
        ops.seed_dir(Path::new(r"C:\Program Files (x86)\NVIDIA Corporation"));
        ops.seed_dir(Path::new(r"C:\NVIDIA\OpenFrankenDriver"));

        ops.reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\Parameters\Global\DrsPath", "NVDRS_PATH", r"C:\ProgramData", RegView::Native64).unwrap();
        ops.reg_ensure_key(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NvApp", RegView::Native64).unwrap();
        ops.reg_set_dword(r"HKCU\SOFTWARE\NVIDIA Corporation\Global\CoProcManager", "ShowContextMenu", 1, RegView::Native64).unwrap();
        ops.reg_set_dword(r"HKCU\SOFTWARE\NVIDIA Corporation\NVControlPanel2\Client", "launchsource", 4, RegView::Native64).unwrap();

        // Seed user/CUDA assets that MUST survive
        let cuda_sample = Path::new(r"C:\ProgramData\NVIDIA Corporation\CUDA Samples\test.cu");
        ops.seed_file(cuda_sample, b"__global__ void k() {}");
        ops.reg_set_string(r"HKLM\SOFTWARE\NVIDIA Corporation\GPU Computing Toolkit\CUDA\v12.8", "Ver", "12.8", RegView::Native64).unwrap();

        run_uninstall_with_ops(&ops, |_, _| {}).expect("uninstall should succeed");

        assert!(!ops.path_is_file(Path::new(r"C:\ProgramData\NVIDIA\NVDisplay.ContainerLocalSystem.log")));
        assert!(!ops.path_is_dir(Path::new(r"C:\ProgramData\NVIDIA")));
        assert!(!ops.path_is_file(Path::new(r"C:\ProgramData\NVIDIA Corporation\Drs\nvdrsdb0.bin")));
        assert!(!ops.path_is_file(Path::new(r"C:\ProgramData\NVIDIA Corporation\GameSessionTelemetry\telemetryPlugin_1120.log")));
        assert!(!ops.path_is_dir(Path::new(r"C:\Program Files (x86)\NVIDIA Corporation")));
        assert!(!ops.path_is_dir(Path::new(r"C:\NVIDIA")));

        assert!(!ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\Parameters\Global\DrsPath", RegView::Native64));
        assert!(!ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NvApp", RegView::Native64));
        assert!(!ops.reg_key_exists(r"HKCU\SOFTWARE\NVIDIA Corporation\Global\CoProcManager", RegView::Native64));
        assert!(!ops.reg_key_exists(r"HKCU\SOFTWARE\NVIDIA Corporation\NVControlPanel2\Client", RegView::Native64));

        // CUDA must remain intact
        assert!(ops.path_is_file(cuda_sample));
        assert!(ops.reg_key_exists(r"HKLM\SOFTWARE\NVIDIA Corporation\GPU Computing Toolkit\CUDA\v12.8", RegView::Native64));
    }
}
