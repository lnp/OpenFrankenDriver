//! Post-install verification, DriverStore NGXCore setup, rollback helpers, NVPI, VC++, and ARP registration.

use std::path::{Path, PathBuf};

use crate::gpu::PackageMeta;
use crate::i18n::tr;
use crate::sys_ops::{ARP_KEY_PATH, SystemOps};
use crate::win32::{self, RegView};

use super::InstallOptions;

pub(super) fn configure_ngx_core<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    newly_added_infs: &[String],
    windows_inf_dir: &Path,
    selected_inf_name: &str,
    primary_inf_name: &str,
    on_crt: &mut G,
) -> Result<(Option<String>, Option<u32>, Option<crate::sys_ops::BgCmd>), String> {
    let selected_low = selected_inf_name.to_ascii_lowercase();
    let primary_low = primary_inf_name.to_ascii_lowercase();
    let mut store_dir: Option<PathBuf> = None;
    for oem in newly_added_infs {
        let full = windows_inf_dir.join(oem);
        if let Some(d) = ops.resolve_driver_store_location(&full.to_string_lossy()) {
            let dir_low = d.to_string_lossy().to_ascii_lowercase();
            if ops.path_is_file(&d.join(selected_inf_name))
                || ops.path_is_file(&d.join(primary_inf_name))
                || dir_low.contains(&selected_low)
                || dir_low.contains(&primary_low)
                || dir_low.contains("nv_")
            {
                store_dir = Some(d);
                break;
            }
        }
    }
    if store_dir.is_none() {
        store_dir = find_latest_nv_driverstore(ops, &selected_low, &primary_low);
    }
    let Some(dir) = store_dir else {
        on_crt("Store: NGX dir not found");
        return Err(format!(
            "{} {selected_inf_name}.",
            tr("NGXCore: не удалось определить папку DriverStore для", "NGXCore: failed to locate DriverStore folder for")
        ));
    };

    let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("nv_dispi");
    let ch_count = dir_name.chars().count();
    let short_dir: String = if ch_count > 16 {
        let head: String = dir_name.chars().take(7).collect();
        let tail: String = dir_name.chars().skip(ch_count - 6).collect();
        format!("{head}..{tail}")
    } else {
        dir_name.to_string()
    };
    on_crt(&format!("Store: {short_dir}"));

    let ngx_key = r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore";
    let prev_full_path = ops.reg_read_string(ngx_key, "FullPath", RegView::Native64);
    let prev_installed = ops.reg_read_dword(ngx_key, "Installed", RegView::Native64);
    ops.reg_set_string(ngx_key, "FullPath", &dir.to_string_lossy(), RegView::Native64)?;
    ops.reg_set_dword(ngx_key, "Installed", 1, RegView::Native64)?;
    ops.log_line(&format!("NGXCore configured: FullPath={}", dir.display()));
    on_crt("NGXCore reg FullPath OK");

    let updater = dir.join("nvngx_update.exe");
    let bg_task = if ops.path_is_file(&updater) {
        Some(ops.spawn_hidden_timeout(&updater, &["-forced_update"], 1_000))
    } else {
        on_crt("NGX: no updater (builtin)");
        None
    };

    Ok((prev_full_path, prev_installed, bg_task))
}

pub(super) fn finish_ngx_update_bg<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    task: Option<crate::sys_ops::BgCmd>,
    on_crt: &mut G,
) {
    let Some(t) = task else {
        return;
    };
    match t.wait() {
        Ok((0, _, false)) => on_crt("NGX: nvngx_update OK"),
        Ok((_, _, true)) => on_crt("NGX: timeout 1s (offln)"),
        Ok((rc, _, false)) => {
            ops.log_line(&format!("nvngx_update.exe returned non-zero {rc} (non-fatal per NVI onError=ignore)"));
            on_crt(&format!("NGX: skipped (rc={rc})"));
        }
        Err(e) => {
            ops.log_line(&format!("nvngx_update.exe launch warning: {e}"));
            on_crt("NGX: skipped (err)");
        }
    }
}

fn find_latest_nv_driverstore(ops: &dyn SystemOps, selected_inf_low: &str, primary_inf_low: &str) -> Option<PathBuf> {
    let repo = ops.system_directory().join("DriverStore").join("FileRepository");
    let entries = ops.dir_entries_mtime(&repo);
    let prefix = format!("{selected_inf_low}_");
    let primary_prefix = format!("{primary_inf_low}_");
    let mut cands: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for (p, mtime) in entries {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
        if (name.starts_with(&prefix) || name.starts_with(&primary_prefix)) && ops.path_is_dir(&p) {
            cands.push((mtime, p));
        }
    }
    cands.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    cands.into_iter().next().map(|(_, p)| p)
}

pub(super) fn confirm_display_install(
    ops: &dyn SystemOps,
    sys32: &Path,
    verify_files: &[String],
    gpu_present: bool,
    install_step_reboot_pending: bool,
    purge_reboot_pending: bool,
    pnp_no_more_items: bool,
    secure_boot: Option<u32>,
    catalog_file: &str,
    expected_driver_version: &str,
) -> Result<bool, String> {
    if !gpu_present {
        ops.log_line("Confirm-install: no NVIDIA PCI GPU detected; staged INF without active hardware binding.");
        return Ok(false);
    }
    let devs = ops.check_nvidia_gpu_devnode_status();
    let mut saw_code14 = false;
    let mut all_disabled = !devs.is_empty();
    for (inst, st, prob) in devs {
        ops.log_line(&format!("Confirm-install devnode: {inst} -> Status=0x{st:08X}, Problem={prob}"));
        if prob != 22 {
            all_disabled = false;
        }
        if prob == 14 {
            ops.log_line(&format!("Confirm-install: {inst} reported Code 14 (CM_PROB_NEED_RESTART); marking reboot required."));
            saw_code14 = true;
            continue;
        }
        if prob == 22 {
            ops.log_line(&format!("Confirm-install: {inst} is disabled (Code 22 / CM_PROB_DISABLED); skipping error check."));
            continue;
        }
        if prob == 52 {
            let sb_note = if secure_boot == Some(1) {
                format!(
                    "{}{catalog_file}.",
                    tr(
                        " В BIOS/UEFI активен Secure Boot — он может блокировать самоподписанный каталог ",
                        " UEFI Secure Boot is enabled — it can block self-signed catalog ",
                    )
                )
            } else {
                String::new()
            };
            return Err(format!(
                "{} ({inst}).{sb_note} {}",
                tr("Подпись драйвера отклонена Windows (Code 52)", "Windows rejected the driver signature (Code 52)"),
                tr("Проверьте установку FrankenDriver.cer в Root/TrustedPublisher. Установка откачена.", "Verify FrankenDriver.cer in Root/TrustedPublisher. Setup rolled back.")
            ));
        }
        if prob == 43 {
            return Err(format!(
                "{} ({inst}). {}",
                tr("Видеокарта сообщила Ошибку 43 (Code 43) сразу после установки драйвера", "GPU reported Code 43 immediately after driver install"),
                tr("Проверьте Hardware ID вашей видеокарты или очистите систему через DDU в Безопасном режиме. Установка откачена.", "Verify your GPU Hardware ID or run DDU in Safe Mode. Setup rolled back.")
            ));
        }
        if prob != 0 {
            return Err(format!(
                "{} ({inst}, Code {prob}, Status=0x{st:08X}). {}",
                tr("Видеокарта вернула ошибку устройства сразу после установки драйвера", "GPU device reported an error immediately after driver install"),
                tr("Установка откачена для сохранения работоспособности системы.", "Setup rolled back to preserve system stability.")
            ));
        }
    }
    if install_step_reboot_pending || saw_code14 {
        ops.log_line("Confirm-install: reboot pending (3010 / Code 14); deferring System32 binary and active driver check until reboot.");
    } else if all_disabled {
        ops.log_line("Confirm-install: all NVIDIA GPUs are disabled (Code 22); skipping System32 binary and active driver binding check.");
    } else {
        let check_active_nvidia = || -> Result<bool, String> {
            let (active_ok, active_vers) = ops.active_nvidia_display_state();
            if !active_ok {
                return Err(if pnp_no_more_items {
                    tr(
                        "pnputil сообщил, что подходящий драйвер не был установлен для найденного GPU (код 259).",
                        "pnputil reported no driver update was applied to the detected GPU (exit 259).",
                    )
                } else {
                    tr(
                        "Confirm-install не пройден: видеодрайвер NVIDIA не привязался к GPU (остался базовый драйвер Windows).",
                        "Confirm-install failed: NVIDIA display driver did not bind to the GPU (Windows Basic Display Adapter remains active).",
                    )
                }
                .to_string());
            }
            if !active_vers.is_empty()
                && !expected_driver_version.is_empty()
                && expected_driver_version != "0.00"
                && !active_vers
                    .iter()
                    .any(|ver| crate::gpu::nvidia_versions_match(ver, expected_driver_version))
            {
                let ver = &active_vers[0];
                if purge_reboot_pending {
                    ops.log_line(&format!(
                        "Confirm-install: old version ({ver} != {expected_driver_version}) remains resident pending reboot from OEM purge."
                    ));
                    return Ok(true);
                }
                return Err(if pnp_no_more_items {
                    format!(
                        "{} ({ver} != {expected_driver_version}).",
                        tr(
                            "pnputil завершил установку с кодом 259, но в системе осталась прежняя версия драйвера",
                            "pnputil exited 259 and left a mismatched driver version active"
                        )
                    )
                } else {
                    format!(
                        "{} ({ver} != {expected_driver_version}).",
                        tr(
                            "Confirm-install не пройден: в системе осталась прежняя версия видеодрайвера",
                            "Confirm-install failed: mismatched NVIDIA display driver version remains active",
                        )
                    )
                });
            }
            Ok(false)
        };

        if pnp_no_more_items && !purge_reboot_pending && check_active_nvidia()? {
            return Ok(true);
        }
        for f in verify_files {
            let p = sys32.join(f);
            if !ops.path_is_file(&p) {
                return Err(format!(
                    "{}: {f}",
                    tr("Confirm-install не пройден: в System32 отсутствует файл", "Confirm-install failed: missing in System32")
                ));
            }
        }
        if !(pnp_no_more_items && !purge_reboot_pending) && check_active_nvidia()? {
            return Ok(true);
        }
    }
    Ok(saw_code14)
}

pub(super) fn backup_existing_display_oems<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    pnputil: &Path,
    prior_display_oems: &[String],
    keep_new_oems: &[String],
    on_crt: &mut G,
) -> Option<PathBuf> {
    let to_backup: Vec<String> = prior_display_oems
        .iter()
        .filter(|oem| !keep_new_oems.iter().any(|k| k.eq_ignore_ascii_case(oem)))
        .cloned()
        .collect();
    if to_backup.is_empty() {
        return None;
    }
    let dir = ops.temp_dir().join(format!("ofd_rollback_backup_{}", ops.pid()));
    let _ = ops.remove_dir_all(&dir);
    if ops.create_dir_all(&dir).is_err() {
        return None;
    }
    let mut exported = 0usize;
    for oem in to_backup {
        // Isolate each exported OEM in its own subdirectory so multi-OEM backups never overwrite shared filenames.
        let sub_name = oem.strip_suffix(".inf").or_else(|| oem.strip_suffix(".INF")).unwrap_or(&oem);
        let oem_dir = dir.join(sub_name);
        if ops.create_dir_all(&oem_dir).is_err() {
            continue;
        }
        let oem_dir_str = oem_dir.to_string_lossy().into_owned();
        match super::cleanup::run_pnputil_with_ticks(
            ops,
            pnputil,
            &["/export-driver", &oem, &oem_dir_str],
            120_000,
            "PNP.BACKUP",
            "pnputil /export-driver",
            on_crt,
        ) {
            Ok((0, _, false)) => {
                ops.log_line(&format!("Backed up prior display OEM {oem} to {}", oem_dir.display()));
                exported += 1;
            }
            Ok((rc, out, to)) => {
                ops.log_line(&format!("Backup /export-driver {oem} non-zero (rc={rc}, timeout={to}): {}", out.trim()));
            }
            Err(e) => {
                ops.log_line(&format!("Backup /export-driver {oem} error: {e}"));
            }
        }
    }
    if exported > 0 {
        Some(dir)
    } else {
        let _ = ops.remove_dir_all(&dir);
        None
    }
}

fn collect_inf_files_recursive(ops: &dyn SystemOps, dir: &Path, out: &mut Vec<PathBuf>) {
    for p in ops.list_dir_paths(dir) {
        if ops.path_is_dir(&p) {
            collect_inf_files_recursive(ops, &p, out);
        } else if p.extension().and_then(|e| e.to_str()).map(|s| s.eq_ignore_ascii_case("inf")).unwrap_or(false) {
            out.push(p);
        }
    }
}

pub(super) fn cleanup_backup_dir_with_ops(ops: &dyn SystemOps, backup_dir: Option<&Path>) {
    if let Some(dir) = backup_dir {
        let _ = ops.remove_dir_all(dir);
    }
}

pub(super) fn rollback_new_oems_with_ops(
    ops: &dyn SystemOps,
    pnputil: &Path,
    oems: &[String],
    backup_dir: Option<&Path>,
    prior_display_store_infs: &[PathBuf],
) {
    let removed_new = !oems.is_empty();
    for oem in oems {
        ops.log_line(&format!("Rolling back newly staged INF: {oem}"));
        let _ = ops.run_hidden_timeout(pnputil, &["/delete-driver", oem, "/uninstall", "/force"], 120_000);
    }
    if let Some(bdir) = backup_dir {
        let mut infs = Vec::new();
        collect_inf_files_recursive(ops, bdir, &mut infs);
        infs.sort();
        for inf in infs {
            let inf_str = inf.to_string_lossy().into_owned();
            ops.log_line(&format!("Restoring previous NVIDIA driver from backup: {inf_str}"));
            match ops.run_hidden_timeout(pnputil, &["/add-driver", &inf_str, "/install"], 120_000) {
                Ok((rc, _, to)) => ops.log_line(&format!("Rollback restore {inf_str}: rc={rc}, timeout={to}")),
                Err(e) => ops.log_line(&format!("Rollback restore {inf_str} error: {e}")),
            }
        }
        cleanup_backup_dir_with_ops(ops, Some(bdir));
    } else if removed_new && !prior_display_store_infs.is_empty() {
        for inf_path in prior_display_store_infs {
            if ops.path_is_file(inf_path) {
                let inf_str = inf_path.to_string_lossy().into_owned();
                ops.log_line(&format!("Re-binding prior DriverStore INF after direct-upgrade rollback: {inf_str}"));
                match ops.run_hidden_timeout(pnputil, &["/add-driver", &inf_str, "/install"], 120_000) {
                    Ok((rc, _, to)) => ops.log_line(&format!("Rollback re-bind {inf_str}: rc={rc}, timeout={to}")),
                    Err(e) => ops.log_line(&format!("Rollback re-bind {inf_str} error: {e}")),
                }
            } else {
                ops.log_line(&format!(
                    "Warning: prior DriverStore INF {} is missing on disk; skipping direct-upgrade re-bind.",
                    inf_path.display()
                ));
            }
        }
    }
}

pub fn install_nvpi_tool_with_ops<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    meta: &PackageMeta,
    on_crt: &mut G,
) -> Result<(), String> {
    let src_dir = pkg_root.join("NVProfileInspector");
    let dst_dir = ops
        .program_files_64()
        .join("NVIDIA Corporation")
        .join("Profile Inspector");
    ops.log_line(&format!("Installing NVIDIA Profile Inspector: {} -> {}", src_dir.display(), dst_dir.display()));
    ops.create_dir_all(&dst_dir)
        .map_err(|e| format!("{} {}: {e}", tr("Не удалось создать", "Failed to create"), dst_dir.display()))?;

    for f in &meta.nvpi_files {
        let src = src_dir.join(f);
        let dst = dst_dir.join(f);
        if ops.path_is_file(&src) {
            if let Some(parent) = dst.parent() {
                let _ = ops.create_dir_all(parent);
            }
            let bytes = ops
                .copy_file(&src, &dst)
                .map_err(|e| format!("{} {f}: {e}", tr("Не удалось скопировать", "Failed to copy")))?;
            ops.log_line(&format!("NVPI copied {f} ({bytes} bytes)"));
        }
    }

    let exe_path = dst_dir.join("nvidiaProfileInspector.exe");
    if ops.path_is_file(&exe_path) {
        if let Some(programs) = ops.sh_folder_path(win32::CSIDL_COMMON_PROGRAMS) {
            let nv_dir = programs.join("NVIDIA Corporation");
            let _ = ops.create_dir_all(&nv_dir);
            let lnk = nv_dir.join("NVIDIA Profile Inspector.lnk");
            let _ = ops.remove_file(&lnk);
            match ops.create_shortcut(&lnk, &exe_path, &dst_dir, &exe_path, "NVIDIA Profile Inspector") {
                Ok(_) => ops.log_line(&format!("Created StartMenu NVPI shortcut: {}", lnk.display())),
                Err(e) => ops.log_line(&format!("StartMenu NVPI shortcut failed: {e}")),
            }
        }
        ops.log_line("NVPI.LNK:StartMenu ok");
        on_crt("NVPI.LNK:StartMenu[OK]");
    } else {
        ops.log_line(&format!("NVPI shortcut skipped: missing {}", exe_path.display()));
    }
    Ok(())
}

pub(super) struct VcppBgTask {
    pub(super) exe_name: String,
    pub(super) task: crate::sys_ops::BgCmd,
}

pub(super) fn spawn_vcpp_runtime_bg(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    exe_name: &str,
    already_ok: bool,
    meta: &PackageMeta,
) -> Option<VcppBgTask> {
    if exe_name.trim().is_empty() {
        return None;
    }
    if already_ok {
        ops.log_line(&format!(
            "{exe_name} already present (>= {}.{}), skipping.",
            meta.vcpp_version, meta.vcpp_min_build
        ));
        return None;
    }
    let exe = pkg_root.join("MSVCRT").join(exe_name);
    if !ops.path_is_file(&exe) {
        return None;
    }
    Some(VcppBgTask {
        exe_name: exe_name.to_string(),
        task: ops.spawn_hidden_timeout(&exe, &["/q", "/norestart"], 180_000),
    })
}

pub(super) fn finish_vcpp_runtime_bg(
    task: Option<VcppBgTask>,
    warnings: &mut Vec<String>,
) -> bool {
    let Some(t) = task else {
        return false;
    };
    let exe_name = t.exe_name;
    match t.task.wait() {
        Ok((0 | 1638, _, false)) => false,
        Ok((3010, _, false)) => true,
        Ok((_, _, true)) => {
            warnings.push(format!(
                "{exe_name} {}",
                tr("превысил таймаут 180с", "exceeded 180s timeout")
            ));
            false
        }
        Ok((rc, out, false)) => {
            warnings.push(format!("{exe_name} rc={rc}: {}", out.trim()));
            false
        }
        Err(e) => {
            warnings.push(format!("{exe_name}: {e}"));
            false
        }
    }
}

pub(super) fn register_arp_and_uninstaller(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    meta: &PackageMeta,
    opts: &InstallOptions,
    vc_needed: bool,
    cert_thumbprint: Option<&str>,
    cert_added_mask: Option<u32>,
    eac_whql_catalog_name: Option<&str>,
) -> Result<(), String> {
    let app_dir = ops.program_files_64().join(ofd_core::constants::APP_DIR_NAME);
    ops.create_dir_all(&app_dir)
        .map_err(|e| format!("{} {}: {e}", tr("Не удалось создать", "Failed to create"), app_dir.display()))?;

    let uninst_exe = app_dir.join(ofd_core::constants::UNINSTALLER_EXE);
    let pkg_uninst = pkg_root.join(ofd_core::constants::UNINSTALLER_EXE);
    let copy_src = if ops.path_is_file(&pkg_uninst) {
        Some(pkg_uninst)
    } else {
        ops.current_exe_path()
    };
    if let Some(src_exe) = copy_src {
        if !src_exe.to_string_lossy().eq_ignore_ascii_case(&uninst_exe.to_string_lossy()) {
            ops.copy_file(&src_exe, &uninst_exe)
                .map_err(|e| format!("{} uninstaller.exe: {e}", tr("Не удалось скопировать", "Failed to copy")))?;
        }
    }

    let physx_manifest = pkg_root.join("PhysX").join("physx_manifest.json");
    if ops.path_is_file(&physx_manifest) {
        let _ = ops.copy_file(&physx_manifest, &app_dir.join("physx_manifest.json"));
    }

    let pkg_meta_src = pkg_root.join("Showcase").join("package_meta.json");
    if ops.path_is_file(&pkg_meta_src) {
        let _ = ops.copy_file(&pkg_meta_src, &app_dir.join("package_meta.json"));
    }

    let uninst_str = uninst_exe.to_string_lossy().into_owned();
    let est_mb = meta.estimate_install_mb(
        opts.install_nvcpl && ops.path_is_dir(&pkg_root.join("Display.NVCPL")),
        opts.install_hdaudio && ops.path_is_dir(&pkg_root.join("HDAudio")),
        opts.install_physx && ops.path_is_dir(&pkg_root.join("PhysX")),
        opts.install_vcpp && vc_needed && ops.path_is_dir(&pkg_root.join("MSVCRT")),
        opts.install_nvpi && ops.path_is_dir(&pkg_root.join("NVProfileInspector")),
    );
    let est_kb = (est_mb.saturating_mul(1024)).min(u32::MAX as u64) as u32;
    ops.reg_set_string(ARP_KEY_PATH, "DisplayName", &format!("OpenFrankenDriver {}", meta.driver_version), RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "DisplayVersion", &meta.driver_version, RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "Publisher", "OpenFrankenDriver", RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "DisplayIcon", &format!("{uninst_str},0"), RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "InstallLocation", &app_dir.to_string_lossy(), RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "UninstallString", &format!("\"{uninst_str}\" --uninstall"), RegView::Native64)?;
    ops.reg_set_string(ARP_KEY_PATH, "QuietUninstallString", &format!("\"{uninst_str}\" --uninstall --silent"), RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "EstimatedSize", est_kb, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "NoModify", 1, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "NoRepair", 1, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "BlockWuApplied", opts.block_wu as u32, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "InstallNvcpl", opts.install_nvcpl as u32, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "InstallHdaudio", opts.install_hdaudio as u32, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "InstallPhysx", opts.install_physx as u32, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "InstallVcpp", opts.install_vcpp as u32, RegView::Native64)?;
    ops.reg_set_dword(ARP_KEY_PATH, "InstallNvpi", opts.install_nvpi as u32, RegView::Native64)?;
    if let Some(thumb) = cert_thumbprint.filter(|t| !t.is_empty()) {
        let _ = ops.reg_set_string(ARP_KEY_PATH, "CertThumbprint", thumb, RegView::Native64);
    }
    if let Some(mask) = cert_added_mask {
        let _ = ops.reg_set_dword(ARP_KEY_PATH, "CertAddedMask", mask, RegView::Native64);
    }
    match eac_whql_catalog_name.filter(|s| !s.trim().is_empty()) {
        Some(cat_name) => {
            let _ = ops.reg_set_string(ARP_KEY_PATH, "EacWhqlCatalogName", cat_name.trim(), RegView::Native64);
        }
        None => ops.reg_delete_value(ARP_KEY_PATH, "EacWhqlCatalogName", RegView::Native64),
    }
    Ok(())
}
