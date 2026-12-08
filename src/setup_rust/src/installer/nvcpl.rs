//! Store NVCPL AppX conflict cleanup and standalone Win32 NVIDIA Control Panel deployment.

use std::path::Path;

use crate::gpu::PackageMeta;
use crate::i18n::tr;
use crate::sys_ops::SystemOps;
use crate::win32::{self, RegView};

pub(super) fn remove_store_nvcpl_if_present(
    ops: &dyn SystemOps,
    sys32: &Path,
    store_pfn: &str,
) -> &'static str {
    let pfn_key = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceSetup\InstalledPfns";
    let pfn_name = if store_pfn.is_empty() {
        "NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj"
    } else {
        store_pfn
    };
    let pkg_prefix: String = pfn_name
        .split('_')
        .next()
        .unwrap_or("NVIDIACorp.NVIDIAControlPanel")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-')
        .collect();
    let has_pfn = ops.reg_value_exists(pfn_key, pfn_name, RegView::Native64);
    if has_pfn {
        ops.reg_delete_value(pfn_key, pfn_name, RegView::Native64);
    }
    let pkg_prefix_low = pkg_prefix.to_ascii_lowercase();
    let has_appx_reg = !pkg_prefix_low.is_empty()
        && [
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Applications",
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\InboxApplications",
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Staged",
            r"HKCU\SOFTWARE\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages",
        ]
        .iter()
        .any(|k| {
            ops.reg_enum_subkeys(k, RegView::Native64)
                .into_iter()
                .any(|sub| sub.to_ascii_lowercase().contains(&pkg_prefix_low))
        });
    if !has_appx_reg {
        return if has_pfn { "AppX NVCPL: pfn cleared" } else { "AppX NVCPL: none" };
    }
    let ps = sys32.join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    if ops.path_is_file(&ps) && !pkg_prefix.is_empty() {
        let ps_cmd = format!(
            "$removed = $false; $errs = @(); \
             try {{ \
               $pkgs = @(Get-AppxPackage -AllUsers -Name '*{pkg_prefix}*' -ErrorAction Stop); \
               if ($pkgs.Count -gt 0) {{ $pkgs | Remove-AppxPackage -AllUsers -ErrorAction Stop; $removed = $true }} \
             }} catch {{ $errs += $_.Exception.Message }}; \
             try {{ \
               $prov = @(Get-AppxProvisionedPackage -Online -ErrorAction Stop | Where-Object {{ $_.DisplayName -like '*{pkg_prefix}*' -or $_.PackageName -like '*{pkg_prefix}*' }}); \
               if ($prov.Count -gt 0) {{ $prov | Remove-AppxProvisionedPackage -Online -ErrorAction Stop | Out-Null; $removed = $true }} \
             }} catch {{ $errs += $_.Exception.Message }}; \
             if ($removed) {{ Write-Output 'REMOVED' }} \
             foreach ($e in $errs) {{ Write-Output ('ERR:' + $e) }}"
        );
        match ops.run_hidden_timeout(
            &ps,
            &["-NoProfile", "-NonInteractive", "-Command", &ps_cmd],
            60_000,
        ) {
            Ok((0, out, false)) => {
                let mut had_err = false;
                for line in out.lines().filter(|l| l.trim_start().starts_with("ERR:")) {
                    ops.log_line(&format!("WARNING: AppX NVCPL cleanup note: {}", line.trim()));
                    had_err = true;
                }
                if out.contains("REMOVED") {
                    return "AppX NVCPL: removed";
                }
                if had_err {
                    return "AppX NVCPL: warn";
                }
            }
            Ok((_, _, true)) => {
                ops.log_line("WARNING: Store NVCPL removal timed out (60s)");
                return "AppX NVCPL: timeout 60s";
            }
            Ok((rc, out, false)) => {
                ops.log_line(&format!("WARNING: Store NVCPL removal exited rc={rc}: {}", out.trim()));
                return "AppX NVCPL: warn";
            }
            Err(e) => {
                ops.log_line(&format!("WARNING: Store NVCPL removal launch failed: {e}"));
                return "AppX NVCPL: warn";
            }
        }
    }
    if has_pfn {
        "AppX NVCPL: pfn cleared"
    } else {
        "AppX NVCPL: none"
    }
}

pub(crate) const NVTWEAK_REG_KEYS: [&str; 2] = [
    r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\NVTweak",
    r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NVTweak",
];

pub(super) fn apply_nvcpl_policy_flags_with_ops(
    ops: &dyn SystemOps,
    startup_flags: &[String],
) -> Result<(), String> {
    for tweak in NVTWEAK_REG_KEYS {
        ops.reg_set_dword(tweak, "EnableNvcplUIOnDCH", 1, RegView::Native64)?;
    }
    let startup_root = r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup";
    for flag in startup_flags {
        ops.reg_set_dword(&format!(r"{startup_root}\{flag}"), "", 1, RegView::Native64)?;
    }
    ops.log_line("NVCPL policy applied: EnableNvcplUIOnDCH=1, Startup\\RemoveControlPanelClient*=1");
    Ok(())
}

fn deploy_nvcpl_files(
    ops: &dyn SystemOps,
    src_dir: &Path,
    dst_dir: &Path,
    names: &[&str],
    required_files: &[String],
    tag: &str,
) -> Result<(), String> {
    for &f in names {
        let src = src_dir.join(f);
        let dst = dst_dir.join(f);
        if ops.path_is_file(&src) {
            if let Some(parent) = dst.parent() {
                let _ = ops.create_dir_all(parent);
            }
            let bytes = ops
                .copy_file(&src, &dst)
                .map_err(|e| format!("{} {f}: {e}", tr("Не удалось скопировать", "Failed to copy")))?;
            ops.log_line(&format!("NVCPL {tag} {f} ({bytes} bytes)"));
        } else if required_files.iter().any(|r| r.eq_ignore_ascii_case(f)) {
            return Err(format!(
                "{}: {}",
                tr("В пакете Display.NVCPL отсутствует обязательный файл", "Required file missing in Display.NVCPL"),
                f
            ));
        } else {
            ops.log_line(&format!("WARNING: NVCPL source missing: {}", src.display()));
        }
    }
    Ok(())
}

pub(super) fn ensure_nvdisplay_container_started<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    has_active_gpu_driver: bool,
    on_crt: &mut G,
) -> bool {
    let container_svc_key = r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem";
    if ops.reg_read_dword(container_svc_key, "Start", RegView::Native64) == Some(4) {
        if let Err(e) = ops.reg_set_dword(container_svc_key, "Start", 2, RegView::Native64) {
            ops.log_line(&format!("WARNING: could not reset NVDisplay.ContainerLocalSystem Start=2: {e}"));
        } else {
            ops.log_line("Re-enabled NVDisplay.ContainerLocalSystem (Start=2 / Auto) before start.");
        }
    }

    let svc_ok = if has_active_gpu_driver {
        let mut ok = ops.start_service("NVDisplay.ContainerLocalSystem", 25_000);
        if !ok {
            ops.log_line("NVDisplay.ContainerLocalSystem not yet running; retrying...");
            std::thread::sleep(std::time::Duration::from_millis(1_500));
            ok = ops.start_service("NVDisplay.ContainerLocalSystem", 15_000);
        }
        ok
    } else {
        ops.log_line("No active NVIDIA display driver (reboot pending or headless); attempting short container start.");
        ops.start_service("NVDisplay.ContainerLocalSystem", 3_000)
    };
    ops.log_line(&format!("SVC.START NVDisplay.ContainerLocalSystem running={svc_ok}"));
    on_crt(if svc_ok { "SVC.START:NVDisplayContainer[OK]" } else { "SVC.START:NVDisplayContainer[WARN]" });
    svc_ok
}

pub(super) fn install_win32_nvcpl_with_ops<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    meta: &PackageMeta,
    warnings: &mut Vec<String>,
    on_crt: &mut G,
) -> Result<(), String> {
    let src_dir = pkg_root.join("Display.NVCPL");
    let dst_dir = ops
        .program_files_64()
        .join("NVIDIA Corporation")
        .join("Control Panel Client");
    ops.log_line(&format!("Installing Win32 NVCPL: {} -> {}", src_dir.display(), dst_dir.display()));

    // Kill only interactive NVCPL/inspector binaries that live in dst_dir; NVDisplay.ContainerLocalSystem
    // runs out of DriverStore and must not endure an 18s stop+restart cycle during file deployment.
    super::cleanup::stop_nv_user_tools(ops);

    ops.create_dir_all(&dst_dir)
        .map_err(|e| format!("{} {}: {e}", tr("Не удалось создать", "Failed to create"), dst_dir.display()))?;
    let nvcpl_refs: Vec<&str> = meta.nvcpl_files.iter().map(|s| s.as_str()).collect();
    deploy_nvcpl_files(ops, &src_dir, &dst_dir, &nvcpl_refs, &meta.nvcpl_required_files, "copied")?;
    on_crt(&format!("NVCPL.CPY:{}_FILES", nvcpl_refs.len()));

    let exe_path = dst_dir.join("nvcplui.exe");
    let exe_str = exe_path.to_string_lossy().into_owned();
    let dst_str = dst_dir.to_string_lossy().into_owned();

    let app_paths = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\nvcplui.exe";
    ops.reg_set_string(app_paths, "", &exe_str, RegView::Native64)?;
    ops.reg_set_string(app_paths, "Path", &dst_str, RegView::Native64)?;

    let ctx_key = r"HKLM\SOFTWARE\Classes\DesktopBackground\Shell\NvControlPanel";
    ops.reg_set_string(ctx_key, "", "NVIDIA Control Panel", RegView::Native64)?;
    ops.reg_set_string(ctx_key, "Icon", &format!("{exe_str},0"), RegView::Native64)?;
    ops.reg_set_string(&format!(r"{ctx_key}\command"), "", &format!("\"{exe_str}\""), RegView::Native64)?;
    on_crt("NVCPL.REG:AppPaths+CtxMenu");

    on_crt("APPX.SCAN:NVIDIAControlPanel");
    let appx_msg = remove_store_nvcpl_if_present(ops, &ops.system_directory(), &meta.nvcpl_store_pfn);
    on_crt(appx_msg);

    let has_active_gpu = ops.active_nvidia_display_state().0;
    if !ensure_nvdisplay_container_started(ops, has_active_gpu, on_crt) && has_active_gpu {
        let msg = tr(
            "Служба NVDisplay.ContainerLocalSystem не запустилась — Панель управления NVIDIA может потребовать перезагрузку.",
            "NVDisplay.ContainerLocalSystem failed to start; NVIDIA Control Panel may require a reboot.",
        );
        ops.log_line(&format!("WARNING: {msg}"));
        warnings.push(msg.to_string());
    }

    if ops.path_is_file(&exe_path) {
        if let Some(desktop) = ops.sh_folder_path(win32::CSIDL_COMMON_DESKTOPDIRECTORY) {
            ops.remove_nvcpl_shortcuts(&desktop);
            let lnk = desktop.join("NVIDIA Control Panel.lnk");
            match ops.create_shortcut(&lnk, &exe_path, &dst_dir, &exe_path, "NVIDIA Control Panel") {
                Ok(_) => ops.log_line(&format!("Created Desktop shortcut: {}", lnk.display())),
                Err(e) => ops.log_line(&format!("Desktop shortcut failed: {e}")),
            }
        }
        if let Some(programs) = ops.sh_folder_path(win32::CSIDL_COMMON_PROGRAMS) {
            let nv_dir = programs.join("NVIDIA Corporation");
            let _ = ops.create_dir_all(&nv_dir);
            ops.remove_nvcpl_shortcuts(&nv_dir);
            let lnk = nv_dir.join("NVIDIA Control Panel.lnk");
            match ops.create_shortcut(&lnk, &exe_path, &dst_dir, &exe_path, "NVIDIA Control Panel") {
                Ok(_) => ops.log_line(&format!("Created StartMenu shortcut: {}", lnk.display())),
                Err(e) => ops.log_line(&format!("StartMenu shortcut failed: {e}")),
            }
        }
        on_crt("NVCPL.LNK:Desktop+StartMenu");
    }

    ops.log_line(&format!("NVCPL post-verify nvcplui.exe present={}", ops.path_is_file(&exe_path)));
    on_crt(if ops.path_is_file(&exe_path) { "NVCPL.VERIFY[OK]" } else { "NVCPL.VERIFY[MISSING]" });
    Ok(())
}
