//! Full driver installation pipeline reproducing all verified NVIDIA NVI / Ext phases.
//! Decoupled from Win32 side-effects via `SystemOps` with transactional `InstallTxn` rollback.

pub(crate) mod cleanup;
mod nvcpl;
mod post_install;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use crate::gpu::{PackageMeta, SystemSummary};
use crate::i18n::tr;
use crate::physx_manifest;
use crate::sys_ops::{ARP_KEY_PATH, LiveWin32Ops, SystemOps};
use crate::win32::{self, RegView};

pub use cleanup::restore_wu_driver_policy_with_ops;
pub use nvcpl::install_win32_nvcpl_with_ops;
pub use post_install::install_nvpi_tool_with_ops;

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub install_nvcpl: bool,
    pub install_hdaudio: bool,
    pub install_physx: bool,
    pub install_vcpp: bool,
    pub install_nvpi: bool,
    pub clean_install: bool,
    pub block_wu: bool,
}

impl Default for InstallOptions {
    fn default() -> Self {
        Self {
            install_nvcpl: true,
            install_hdaudio: true,
            install_physx: true,
            install_vcpp: true,
            install_nvpi: true,
            clean_install: false,
            block_wu: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct InstallReport {
    pub reboot_required: bool,
    pub installed_components: Vec<String>,
    pub warnings: Vec<String>,
    pub log_path: PathBuf,
}

enum UndoOp {
    DeleteCert {
        certutil: PathBuf,
        store: String,
        thumbprint: String,
    },
    DeleteRegTree(String, RegView),
    RestoreRegDword {
        key: String,
        value_name: String,
        prev: Option<u32>,
        view: RegView,
    },
    RemoveDirAll(PathBuf),
    RestoreDirBackup {
        bak_dir: PathBuf,
        dst_dir: PathBuf,
    },
    UninstallPhysx(Option<PathBuf>),
    RestoreWuPolicySnapshot { prev_excl: u32, prev_search: u32 },
    RestoreNgxCore {
        full_path: Option<String>,
        installed: Option<u32>,
    },
}

fn validate_nvcpl_required_files(ops: &dyn SystemOps, nvcpl_src: &Path, meta: &PackageMeta) -> Result<(), String> {
    let missing_req: Vec<&str> = meta
        .nvcpl_required_files
        .iter()
        .map(String::as_str)
        .filter(|f| !ops.path_is_file(&nvcpl_src.join(f)))
        .collect();
    if !missing_req.is_empty() {
        return Err(format!(
            "{}: {}",
            tr("В пакете Display.NVCPL отсутствуют обязательные файлы", "Required files missing in Display.NVCPL"),
            missing_req.join(", ")
        ));
    }
    Ok(())
}

fn validate_package_inputs(ops: &dyn SystemOps, pkg_root: &Path, meta: &PackageMeta, opts: &InstallOptions) -> Result<(), String> {
    if opts.install_nvcpl && ops.path_is_dir(&pkg_root.join("Display.NVCPL")) {
        validate_nvcpl_required_files(ops, &pkg_root.join("Display.NVCPL"), meta)?;
    }
    if opts.install_physx {
        let pm = pkg_root.join("PhysX").join("physx_manifest.json");
        if ops.path_is_file(&pm) {
            let txt = ops.read_to_string(&pm)?;
            let parsed = physx_manifest::parse_manifest(&txt)?;
            for cf in &parsed.confirm_files {
                let matching_src = parsed
                    .copy_files
                    .iter()
                    .find(|c| c.target.replace('/', "\\").eq_ignore_ascii_case(&cf.replace('/', "\\")));
                if let Some(item) = matching_src {
                    let src_file = pkg_root.join("PhysX").join(&item.source);
                    if !ops.path_is_file(&src_file) {
                        return Err(format!(
                            "{}: {}",
                            tr("В пакете PhysX отсутствует обязательный файл", "Required PhysX payload file missing"),
                            item.source
                        ));
                    }
                }
            }
        }
    }
    if opts.install_hdaudio && ops.path_is_dir(&pkg_root.join("HDAudio")) {
        let hda_list: Vec<&str> = if meta.hdaudio_infs.is_empty() {
            vec!["nvhda.inf"]
        } else {
            meta.hdaudio_infs.iter().map(|s| s.as_str()).collect()
        };
        for hda in hda_list {
            let hp = pkg_root.join("HDAudio").join(hda);
            if !ops.path_is_file(&hp) {
                return Err(format!(
                    "{}: {hda}",
                    tr("В пакете HDAudio отсутствует INF-файл", "Missing INF in HDAudio package")
                ));
            }
        }
    }
    if opts.install_nvpi && ops.path_is_dir(&pkg_root.join("NVProfileInspector")) {
        let nvpi_req: Vec<&str> = if meta.nvpi_files.is_empty() {
            vec!["nvidiaProfileInspector.exe"]
        } else {
            meta.nvpi_files.iter().map(|s| s.as_str()).collect()
        };
        for nf in nvpi_req {
            let np = pkg_root.join("NVProfileInspector").join(nf);
            if !ops.path_is_file(&np) {
                return Err(format!(
                    "{}: {nf}",
                    tr("В пакете NVProfileInspector отсутствует файл", "Missing file in NVProfileInspector package")
                ));
            }
        }
    }
    Ok(())
}

struct InstallTxn {
    backup_dir: Option<PathBuf>,
    new_oems: Vec<String>,
    undo_ops: Vec<UndoOp>,
    committed: bool,
}

impl InstallTxn {
    fn new() -> Self {
        Self {
            backup_dir: None,
            new_oems: Vec::new(),
            undo_ops: Vec::new(),
            committed: false,
        }
    }

    fn rollback(&mut self, ops: &dyn SystemOps, pnputil: &Path) {
        if self.committed {
            return;
        }
        ops.log_line("=== Transaction Rollback Started ===");
        while let Some(op) = self.undo_ops.pop() {
            match op {
                UndoOp::DeleteCert { certutil, store, thumbprint } => {
                    let _ = ops.run_hidden_timeout(&certutil, &["-delstore", &store, &thumbprint], 15_000);
                }
                UndoOp::RestoreWuPolicySnapshot { prev_excl, prev_search } => {
                    cleanup::apply_wu_policy_snapshot(ops, Some(prev_excl), Some(prev_search));
                }
                UndoOp::RestoreNgxCore { full_path, installed } => {
                    let ngx_key = r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore";
                    match full_path {
                        Some(fp) => {
                            let _ = ops.reg_set_string(ngx_key, "FullPath", &fp, RegView::Native64);
                            match installed {
                                Some(v) => {
                                    let _ = ops.reg_set_dword(ngx_key, "Installed", v, RegView::Native64);
                                }
                                None => ops.reg_delete_value(ngx_key, "Installed", RegView::Native64),
                            }
                        }
                        None => ops.reg_delete_tree(ngx_key, RegView::Native64),
                    }
                }
                UndoOp::DeleteRegTree(k, v) => ops.reg_delete_tree(&k, v),
                UndoOp::RestoreRegDword { key, value_name, prev, view } => match prev {
                    Some(val) => {
                        let _ = ops.reg_set_dword(&key, &value_name, val, view);
                    }
                    None => ops.reg_delete_value(&key, &value_name, view),
                },
                UndoOp::UninstallPhysx(root) => physx_manifest::uninstall_with_ops(ops, root.as_deref()),
                UndoOp::RemoveDirAll(d) => {
                    let _ = ops.remove_dir_all(&d);
                }
                UndoOp::RestoreDirBackup { bak_dir, dst_dir } => {
                    for existing in ops.list_dir_paths(&dst_dir) {
                        if ops.path_is_file(&existing) {
                            let _ = ops.remove_file(&existing);
                        }
                    }
                    let _ = ops.create_dir_all(&dst_dir);
                    for p in ops.list_dir_paths(&bak_dir) {
                        if ops.path_is_file(&p) {
                            if let Some(name) = p.file_name() {
                                let _ = ops.copy_file(&p, &dst_dir.join(name));
                            }
                        }
                    }
                    let _ = ops.remove_dir_all(&bak_dir);
                }
            }
        }
        if !self.new_oems.is_empty() || self.backup_dir.is_some() {
            post_install::rollback_new_oems_with_ops(ops, pnputil, &self.new_oems, self.backup_dir.as_deref());
            self.backup_dir = None;
            self.new_oems.clear();
        }
    }

    fn commit(&mut self, ops: &dyn SystemOps) {
        self.committed = true;
        for op in self.undo_ops.drain(..) {
            if let UndoOp::RestoreDirBackup { bak_dir, .. } = op {
                let _ = ops.remove_dir_all(&bak_dir);
            }
        }
        post_install::cleanup_backup_dir_with_ops(ops, self.backup_dir.as_deref());
        self.backup_dir = None;
    }
}

fn newly_added_nvidia_oems(
    ops: &dyn SystemOps,
    windows_inf_dir: &Path,
    before_infs: &std::collections::BTreeSet<String>,
    pnp_out: &str,
    meta: &PackageMeta,
) -> Vec<String> {
    let diff: std::collections::BTreeSet<String> = ops
        .snapshot_oem_infs(windows_inf_dir)
        .difference(before_infs)
        .cloned()
        .collect();
    if diff.is_empty() {
        return Vec::new();
    }
    let published = crate::gpu::extract_oem_infs_from_output(pnp_out);
    let nv_all = ops.find_nvidia_oem_infs(windows_inf_dir, &meta.inf_markers_all);
    diff.into_iter()
        .filter(|oem| {
            published.iter().any(|p| p.eq_ignore_ascii_case(oem))
                || nv_all.iter().any(|nv| nv.eq_ignore_ascii_case(oem))
        })
        .collect()
}

fn push_dir_backup_undo(
    ops: &dyn SystemOps,
    dst_dir: &Path,
    key_file: &str,
    bak_prefix: &str,
    txn: &mut InstallTxn,
) -> bool {
    let had_existing = ops.path_is_file(&dst_dir.join(key_file));
    if !had_existing {
        txn.undo_ops.push(UndoOp::RemoveDirAll(dst_dir.to_path_buf()));
        return false;
    }
    let bak_dir = ops.temp_dir().join(format!("{bak_prefix}_{}", ops.pid()));
    let _ = ops.remove_dir_all(&bak_dir);
    if ops.create_dir_all(&bak_dir).is_ok() {
        let mut backed_any = false;
        for p in ops.list_dir_paths(dst_dir) {
            if ops.path_is_file(&p) {
                if let Some(name) = p.file_name() {
                    if ops.copy_file(&p, &bak_dir.join(name)).is_ok() {
                        backed_any = true;
                    }
                }
            }
        }
        if backed_any {
            txn.undo_ops.push(UndoOp::RestoreDirBackup {
                bak_dir,
                dst_dir: dst_dir.to_path_buf(),
            });
        } else {
            let _ = ops.remove_dir_all(&bak_dir);
        }
    }
    true
}

fn rollback_with_ngx<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    pnputil: &Path,
    txn: &mut InstallTxn,
    ngx_bg_task: &mut Option<crate::sys_ops::BgCmd>,
    on_crt: &mut G,
) {
    post_install::finish_ngx_update_bg(ops, ngx_bg_task.take(), on_crt);
    txn.rollback(ops, pnputil);
}

fn cleanup_rotated_certs(ops: &dyn SystemOps, certutil: &Path, old_thumb: &str, old_mask: u32) {
    for (idx, store) in ["Root", "CA", "TrustedPublisher"].iter().enumerate() {
        if (old_mask & (1u32 << idx)) != 0 {
            let _ = ops.run_hidden_timeout(certutil, &["-delstore", store, old_thumb], 15_000);
        }
    }
}

fn import_package_certs(
    ops: &dyn SystemOps,
    certutil: &Path,
    cer_str: &str,
    thumb_opt: Option<&str>,
    txn: &mut InstallTxn,
    pnputil: &Path,
    warnings: &mut Vec<String>,
    on_crt: &mut dyn FnMut(&str),
) -> Result<u32, String> {
    let mut cert_added_mask: u32 = 0;
    for (idx, store) in ["Root", "CA", "TrustedPublisher"].iter().enumerate() {
        let store = *store;
        let required = store != "CA";
        let already_present = match thumb_opt {
            Some(thumb) => matches!(
                ops.run_hidden_timeout(certutil, &["-verifystore", store, thumb], 10_000),
                Ok((0, _, false))
            ),
            None => true,
        };
        match ops.run_hidden_timeout(certutil, &["-addstore", "-f", store, cer_str], 15_000) {
            Ok((0, _, false)) => {
                on_crt(&format!("CERT[{store}]=0x0"));
                if !already_present {
                    cert_added_mask |= 1u32 << idx;
                    if let Some(thumb) = thumb_opt {
                        txn.undo_ops.push(UndoOp::DeleteCert {
                            certutil: certutil.to_path_buf(),
                            store: store.to_string(),
                            thumbprint: thumb.to_string(),
                        });
                    }
                }
            }
            Ok((_, _, true)) => {
                on_crt(&format!("CERT[{store}]=TIMEOUT"));
                let msg = format!("{}: certutil ({store}) timeout 15s", tr("Не удалось импортировать сертификат", "Certificate import failed"));
                if required {
                    txn.rollback(ops, pnputil);
                    return Err(msg);
                }
                warnings.push(msg);
            }
            Ok((rc, out, false)) => {
                on_crt(&format!("CERT[{store}]=ERR({rc})"));
                let msg = format!("{} ({store}, rc={rc}): {}", tr("Не удалось импортировать сертификат", "Certificate import failed"), out.trim());
                if required {
                    txn.rollback(ops, pnputil);
                    return Err(msg);
                }
                warnings.push(msg);
            }
            Err(e) => {
                on_crt(&format!("CERT[{store}]=FAIL"));
                let msg = format!("certutil ({store}): {e}");
                if required {
                    txn.rollback(ops, pnputil);
                    return Err(msg);
                }
                warnings.push(msg);
            }
        }
    }
    Ok(cert_added_mask)
}

#[allow(clippy::too_many_arguments)]
fn install_optional_inf_group(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    subdir: &str,
    infs: &[String],
    windows_inf_dir: &Path,
    pnputil: &Path,
    meta: &PackageMeta,
    txn: &mut InstallTxn,
    reboot_required: &mut bool,
    warnings: &mut Vec<String>,
    installed: &mut Vec<String>,
    on_crt: &mut dyn FnMut(&str),
    log_prefix: &str,
    crt_prefix: &str,
    ok_detail: Option<&str>,
    remove_phantom_first: bool,
    installed_label: String,
) {
    let mut installed_any = false;
    let mut phantom_done = false;
    for inf_name in infs {
        let inf_path = pkg_root.join(subdir).join(inf_name);
        if !ops.path_is_file(&inf_path) {
            continue;
        }
        if remove_phantom_first && !phantom_done {
            let ph = ops.remove_phantom_nvidia_devices();
            on_crt(&format!("{crt_prefix}.PHANTOM={ph}"));
            phantom_done = true;
        }
        on_crt(&format!("{crt_prefix}.PNP:{inf_name}"));
        let before = ops.snapshot_oem_infs(windows_inf_dir);
        let inf_str = inf_path.to_string_lossy().into_owned();
        match ops.run_hidden_timeout(pnputil, &["/add-driver", &inf_str, "/install"], 60_000) {
            Ok((rc @ (0 | 259 | 3010), ref out, false)) => {
                for oem in newly_added_nvidia_oems(ops, windows_inf_dir, &before, out, meta) {
                    if !txn.new_oems.contains(&oem) {
                        txn.new_oems.push(oem);
                    }
                }
                if rc == 3010 {
                    *reboot_required = true;
                    on_crt(&format!("{crt_prefix}.OK[REBOOT]"));
                } else if let Some(detail) = ok_detail {
                    on_crt(&format!("{crt_prefix}.OK[{detail}]"));
                } else {
                    on_crt(&format!("{crt_prefix}.OK"));
                }
                installed_any = true;
            }
            Ok((_, _, true)) => {
                warnings.push(format!("{inf_name}: {}", tr("pnputil превысил таймаут 60с", "pnputil exceeded 60s timeout")));
                on_crt(&format!("{crt_prefix}.TIMEOUT[60s]"));
            }
            Ok((rc, out, false)) => {
                warnings.push(format!("{log_prefix} {inf_name} rc={rc}: {}", out.trim()));
                on_crt(&format!("{crt_prefix}.WARN[{rc}]"));
            }
            Err(e) => warnings.push(format!("{log_prefix} {inf_name}: {e}")),
        }
    }
    if installed_any {
        installed.push(installed_label);
    }
}

pub fn run_install<F, G>(
    pkg_root: &Path,
    meta: &PackageMeta,
    sys: &SystemSummary,
    opts: &InstallOptions,
    on_progress: F,
    on_crt: G,
) -> Result<InstallReport, String>
where
    F: FnMut(u32, &str),
    G: FnMut(&str),
{
    run_install_with_ops(&LiveWin32Ops, pkg_root, meta, sys, opts, on_progress, on_crt)
}

pub fn run_install_with_ops<F, G>(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    meta: &PackageMeta,
    sys: &SystemSummary,
    opts: &InstallOptions,
    mut on_progress: F,
    mut on_crt: G,
) -> Result<InstallReport, String>
where
    F: FnMut(u32, &str),
    G: FnMut(&str),
{
    if ops.is_safe_mode() {
        return Err(tr(
            "Установка видеодрайвера в безопасном режиме (Safe Mode) не поддерживается.",
            "GPU driver installation in Windows Safe Mode is not supported.",
        ).to_string());
    }

    let mut reboot_required = false;
    let mut installed = Vec::new();
    let mut warnings = Vec::new();
    let mut txn = InstallTxn::new();
    let sys32 = ops.system_directory();
    let windows_inf_dir = ops.windows_inf_dir();
    let pnputil = sys32.join("pnputil.exe");

    ops.log_line(&format!(
        "=== Starting OpenFrankenDriver {} install (nvcpl={}, hdaudio={}, physx={}, vcpp={}, nvpi={}, clean={}, block_wu={}) ===",
        meta.driver_version, opts.install_nvcpl, opts.install_hdaudio, opts.install_physx, opts.install_vcpp, opts.install_nvpi, opts.clean_install, opts.block_wu
    ));
    let (os_build, _, sb) = ops.read_windows_diag_info();
    let sb_s = sb.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string());
    on_crt(&format!("SYS.INIT[{os_build}] SB={sb_s} SAFE=0"));
    on_crt(&format!("PKG.VER={} VC64={} VC86={}", meta.driver_version, sys.vc_x64_ok as u8, sys.vc_x86_ok as u8));
    for h in sys.hwids.iter().take(4) {
        on_crt(&format!("ENUM:{h}"));
    }

    // Pre-validate read-only package inputs BEFORE stopping active services/containers or making any changes.
    let cer = pkg_root.join("FrankenDriver").join("FrankenDriver.cer");
    if !ops.path_is_file(&cer) {
        on_crt("CERT:MISSING");
        return Err(tr(
            "Сертификат FrankenDriver.cer не найден в пакете установки.",
            "FrankenDriver.cer was not found inside the installer package.",
        ).to_string());
    }
    let catalog_path = pkg_root.join("Display.Driver").join(&meta.catalog_file);
    let cert_thumbprint = match ops.verify_package_cert(&cer, &catalog_path) {
        Ok(thumb) => thumb,
        Err(e) => {
            on_crt("CERT:MISMATCH");
            return Err(format!(
                "{}: {e}",
                tr("Проверка сертификата FrankenDriver.cer не пройдена", "FrankenDriver.cer verification failed")
            ));
        }
    };
    let display_dir = pkg_root.join("Display.Driver");
    let target_inf = ops.select_display_inf(
        &display_dir,
        &sys.hwids,
        &meta.mutant_hwids,
        &meta.display_inf,
        &meta.catalog_file,
        &meta.inf_bypass_markers,
    );
    if !ops.path_is_file(&target_inf) {
        return Err(format!("{}: {}", tr("Не найден INF-файл видеодрайвера", "Display INF not found"), target_inf.display()));
    }
    let inf_name = target_inf.file_name().and_then(|n| n.to_str()).unwrap_or(&meta.display_inf);
    // Pre-validate downstream NVCPL/PhysX/NVPI inputs BEFORE stopping services/containers or PnP driver changes.
    validate_package_inputs(ops, pkg_root, meta, opts)?;

    // Step 1: Stop active tray/CPL/container processes & services (non-destructive until package stage succeeds!)
    on_progress(5, tr("[1/10] Подготовка системы и остановка служб...", "[1/10] Preparing system & stopping active services..."));
    cleanup::stop_processes_and_services_pre_stage(ops, meta, opts.clean_install, &mut on_crt);

    // Step 2: Import validated FrankenDriver.cer into Root, CA, TrustedPublisher
    on_progress(12, tr("[2/10] Импорт сертификата подписи каталога...", "[2/10] Importing catalog signing certificate..."));
    let certutil = sys32.join("certutil.exe");
    let cer_str = cer.to_string_lossy().into_owned();
    let thumb_opt = cert_thumbprint.as_deref().filter(|t| !t.is_empty());
    let cert_added_mask = import_package_certs(
        ops,
        &certutil,
        &cer_str,
        thumb_opt,
        &mut txn,
        &pnputil,
        &mut warnings,
        &mut on_crt,
    )?;

    // Step 3: Pre-configure telemetry container plugin DisableLoad=1 (restoring only DisableLoad on rollback)
    on_progress(18, tr("[3/10] Отключение телеметрии контейнера и настройка политик...", "[3/10] Disabling telemetry plugins & applying policies..."));
    for svc_sub in &meta.disable_load_services {
        let prev = ops.reg_read_dword(svc_sub, "DisableLoad", RegView::Native64);
        let _ = ops.reg_set_dword(svc_sub, "DisableLoad", 1, RegView::Native64);
        txn.undo_ops.push(UndoOp::RestoreRegDword {
            key: svc_sub.clone(),
            value_name: "DisableLoad".to_string(),
            prev,
            view: RegView::Native64,
        });
    }
    on_crt("REG:PLUGINS.DisableLoad=1");

    // Step 4: Verify/stage new driver package first BEFORE any destructive cleanup
    on_progress(24, tr("[4/10] Проверка и подготовка пакета видеодрайвера (stage)...", "[4/10] Verifying & staging display driver package..."));
    on_crt(&format!("MATCH.INF=>{inf_name}"));

    let prior_display_oems = ops.find_nvidia_display_oem_infs(&windows_inf_dir, &meta.inf_markers_display);
    let before_infs = ops.snapshot_oem_infs(&windows_inf_dir);
    let inf_arg = target_inf.to_string_lossy().into_owned();
    let mut stage_out = String::new();
    let mut keep_staged_infs: Vec<String> = Vec::new();
    if !prior_display_oems.is_empty() {
        let (stage_rc, out, stage_timed_out) = match ops.run_hidden_timeout(&pnputil, &["/add-driver", &inf_arg], 120_000) {
            Ok(res) => res,
            Err(e) => {
                on_crt("PNP.STAGE_ERR");
                txn.rollback(ops, &pnputil);
                return Err(e);
            }
        };
        if stage_timed_out {
            on_crt("PNP.STAGE_TIMEOUT");
            txn.rollback(ops, &pnputil);
            return Err(tr(
                "pnputil /add-driver (stage) превысил таймаут 120с.",
                "pnputil exceeded the 120s timeout while staging the driver package.",
            ).to_string());
        }
        match stage_rc {
            0 | 259 => {}
            3010 => reboot_required = true,
            other => {
                on_crt(&format!("PNP.STAGE_ERR[{other}]"));
                txn.rollback(ops, &pnputil);
                return Err(format!(
                    "{} {} (rc={other}):\n{}",
                    tr("pnputil отклонил пакет", "pnputil rejected driver package"),
                    target_inf.display(),
                    out.trim()
                ));
            }
        }
        stage_out = out;
        let newly_staged_only = newly_added_nvidia_oems(ops, &windows_inf_dir, &before_infs, &stage_out, meta);
        keep_staged_infs = newly_staged_only.clone();
        for published in crate::gpu::extract_oem_infs_from_output(&stage_out) {
            if !keep_staged_infs.iter().any(|x| x.eq_ignore_ascii_case(&published)) {
                keep_staged_infs.push(published);
            }
        }
        txn.new_oems = newly_staged_only;

        // Export existing Display OEM(s) to a temporary rollback backup BEFORE replacing Display OEMs
        txn.backup_dir = post_install::backup_existing_display_oems(
            ops,
            &windows_inf_dir,
            &pnputil,
            &keep_staged_infs,
            &meta.inf_markers_display,
        );
        if txn.backup_dir.is_some() {
            on_crt("BACKUP:OLD_DRV[OK]");
        } else {
            warnings.push(tr(
                "Не удалось экспортировать резервную копию прежнего видеодрайвера (pnputil /export-driver).",
                "Failed to export backup of previous display driver (pnputil /export-driver).",
            ).to_string());
        }
    } else {
        on_crt("PNP.STAGE:SKIP_CLEAN");
    }

    if opts.clean_install {
        // Inputs were pre-validated above; uninstall legacy NVIDIA VulkanRT BEFORE pnputil /install so it cannot delete the new vulkan-1.dll.
        cleanup::uninstall_legacy_nvidia_vulkan_rt(ops);
    }

    // Step 5: Replace Display OEM only (backed up above) and run /install; defer destructive cleanup until display confirm succeeds!
    on_progress(32, tr("[5/10] Установка видеодрайвера NVIDIA (pnputil)...", "[5/10] Installing NVIDIA Display Driver (pnputil)..."));
    let purge_reboot_pending = !prior_display_oems.is_empty()
        && cleanup::purge_old_nvidia_oems(ops, &windows_inf_dir, &pnputil, &keep_staged_infs, true, &meta.inf_markers_display, &mut on_crt);
    if purge_reboot_pending {
        reboot_required = true;
    }

    on_crt("PNP.ADD:/install");
    let mut next_tick_ms = 2_000u64;
    let mut next_disk_log_ms = 12_000u64;
    let mut tick_fn = |elapsed_ms: u64| {
        if elapsed_ms >= next_tick_ms {
            let secs = elapsed_ms / 1000;
            on_crt(&format!("PNP.INSTALL[{secs}s]"));
            next_tick_ms += 2_000;
        }
        if elapsed_ms >= next_disk_log_ms {
            ops.log_line(&format!("pnputil heartbeat [{}s] still running...", elapsed_ms / 1000));
            next_disk_log_ms += 12_000;
        }
    };
    let (pnp_rc, pnp_out, pnp_timed_out) = match ops.run_hidden_timeout_with_ticks(
        &pnputil,
        &["/add-driver", &inf_arg, "/install"],
        600_000,
        &mut tick_fn,
    ) {
        Ok(res) => res,
        Err(e) => {
            on_crt("PNP.ERR[SPAWN]");
            txn.new_oems = newly_added_nvidia_oems(ops, &windows_inf_dir, &before_infs, &stage_out, meta);
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
    };
    let combined_pnp_out = format!("{stage_out}\n{pnp_out}");
    txn.new_oems = newly_added_nvidia_oems(ops, &windows_inf_dir, &before_infs, &combined_pnp_out, meta);
    if pnp_timed_out {
        on_crt("PNP.ERR[TIMEOUT]");
        txn.rollback(ops, &pnputil);
        return Err(tr(
            "pnputil /install превысил защитный таймаут (600с). Установка отменена.",
            "pnputil /install exceeded the 600s safety timeout. Setup was rolled back.",
        ).to_string());
    }
    let install_step_reboot_pending = pnp_rc == 3010 || (pnp_rc == 259 && purge_reboot_pending);
    match pnp_rc {
        0 => {}
        259 => {
            ops.log_line("Warning: pnputil /add-driver /install returned 259 (ERROR_NO_MORE_ITEMS).");
            if !sys.hwids.is_empty() && !purge_reboot_pending {
                let devs = ops.check_nvidia_gpu_devnode_status();
                let has_code14 = devs.iter().any(|(_, _, prob)| *prob == 14);
                let all_disabled = !devs.is_empty() && devs.iter().all(|(_, _, prob)| *prob == 22);
                let has_blocking_prob = devs.iter().any(|(_, _, prob)| *prob != 0 && *prob != 14 && *prob != 22);
                if has_code14 {
                    reboot_required = true;
                }
                if !has_blocking_prob && !has_code14 && !all_disabled {
                    let (active_ok, active_ver) = ops.active_nvidia_display_state();
                    if !active_ok {
                        txn.rollback(ops, &pnputil);
                        return Err(tr(
                            "pnputil сообщил, что подходящий драйвер не был установлен для найденного GPU (код 259).",
                            "pnputil reported no driver update was applied to the detected GPU (exit 259).",
                        ).to_string());
                    }
                    if let Some(active_ver) = active_ver {
                        if !crate::gpu::nvidia_versions_match(&active_ver, &meta.driver_version) {
                            txn.rollback(ops, &pnputil);
                            return Err(format!(
                                "{} ({active_ver} != {}).",
                                tr(
                                    "pnputil завершил установку с кодом 259, но в системе осталась прежняя версия драйвера",
                                    "pnputil exited 259 and left a mismatched driver version active"
                                ),
                                meta.driver_version
                            ));
                        }
                    }
                }
            }
        }
        3010 => reboot_required = true,
        other => {
            on_crt(&format!("PNP.ERR[{other}]"));
            txn.rollback(ops, &pnputil);
            return Err(format!(
                "{} {other} ({}):\n{}",
                tr("pnputil вернул ошибку", "pnputil failed with code"),
                target_inf.display(),
                pnp_out.trim()
            ));
        }
    }
    let newly_added_infs = txn.new_oems.clone();
    ops.log_line(&format!("New oem*.inf after Display install: {:?}", newly_added_infs));
    let mut active_oems = newly_added_infs.clone();
    if active_oems.is_empty() {
        active_oems = keep_staged_infs.clone();
    }
    let oem_label = active_oems.first().map(|s| s.as_str()).unwrap_or("nv_dispi");
    on_crt(&format!("PNP.MOUNT:+{oem_label}[0x0]"));
    installed.push(format!("{} {}", tr("Видеодрайвер NVIDIA", "NVIDIA Display Driver"), meta.driver_version));

    // Step 6: Verify display installation FIRST, then safely run destructive legacy/clean purge + configure NGXCore, NVCPL policies, MSI interrupts
    on_progress(52, tr("[6/10] Проверка установки, DLSS / NGXCore и прерываний...", "[6/10] Verifying install, DLSS / NGXCore & interrupts..."));
    match post_install::confirm_display_install(
        ops,
        &sys32,
        &meta.display_verify_files,
        !sys.hwids.is_empty(),
        install_step_reboot_pending,
        purge_reboot_pending,
        sb,
        &meta.catalog_file,
        &meta.driver_version,
    ) {
        Ok(saw_code14) => {
            if saw_code14 {
                reboot_required = true;
            }
        }
        Err(e) => {
            on_crt("VERIFY:FAIL");
            txn.rollback(ops, &pnputil);
            return Err(e);
        }
    }
    on_crt("VERIFY:nvinfo+devnode[OK]");

    // Now that the display driver is confirmed healthy, perform deferred cache/legacy/clean cleanup safely
    if opts.clean_install {
        cleanup::cleanup_legacy_and_caches(ops, meta, true);
        on_crt("CACHE.PURGE:NV+GL+DRS");
        let mut keep_after_install = keep_staged_infs.clone();
        for o in &active_oems {
            if !keep_after_install.iter().any(|x| x.eq_ignore_ascii_case(o)) {
                keep_after_install.push(o.clone());
            }
        }
        if cleanup::purge_old_nvidia_oems(ops, &windows_inf_dir, &pnputil, &keep_after_install, false, &meta.inf_markers_all, &mut on_crt) {
            reboot_required = true;
        }
        cleanup::cleanup_existing_driver_after_stage(ops, pkg_root, meta, &mut on_crt);
        let _ = ops.remove_phantom_nvidia_devices();
    } else {
        cleanup::cleanup_legacy_and_caches(ops, meta, false);
        on_crt("CACHE.PURGE:NV+GL");
        let _ = cleanup::cleanup_official_arp_entries(ops, meta, false);
        on_crt("ARP.CLEAN:CONFLICTS");
    }

    if opts.install_nvcpl {
        for nvtweak_key in [
            r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\NVTweak",
            r"HKLM\SOFTWARE\NVIDIA Corporation\Global\NVTweak",
        ] {
            let prev = ops.reg_read_dword(nvtweak_key, "EnableNvcplUIOnDCH", RegView::Native64);
            txn.undo_ops.push(UndoOp::RestoreRegDword {
                key: nvtweak_key.to_string(),
                value_name: "EnableNvcplUIOnDCH".to_string(),
                prev,
                view: RegView::Native64,
            });
        }
        for flag in &meta.nvcpl_reg_startup_flags {
            let startup_key = format!(r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\{flag}");
            if !ops.reg_key_exists(&startup_key, RegView::Native64) {
                txn.undo_ops.push(UndoOp::DeleteRegTree(startup_key, RegView::Native64));
            }
        }
        let _ = nvcpl::apply_nvcpl_policy_flags_with_ops(ops, &meta.nvcpl_reg_startup_flags);
        on_crt("REG:NVTweak.DCH_UI=1");
    }

    let mut ngx_bg_task = match post_install::configure_ngx_core(
        ops,
        &active_oems,
        &windows_inf_dir,
        inf_name,
        &meta.display_inf,
        &mut on_crt,
    ) {
        Ok((prev_full, prev_inst, bg_task)) => {
            txn.undo_ops.push(UndoOp::RestoreNgxCore {
                full_path: prev_full,
                installed: prev_inst,
            });
            bg_task
        }
        Err(e) => {
            warnings.push(e);
            None
        }
    };

    if ops.check_and_fix_msi_interrupt_mode() {
        reboot_required = true;
        on_crt("MSI.FIX:REBOOT_REQ");
    } else {
        on_crt("MSI.CHK:VEN_10DE[OK]");
    }
    let dangling_refs: Vec<&str> = meta.dangling_root_devices.iter().map(String::as_str).collect();
    let removed_root = if dangling_refs.is_empty() {
        0
    } else {
        ops.remove_dangling_root_devices(&dangling_refs)
    };
    on_crt(&format!("DEV.PRUNE:ROOT={removed_root}"));

    // Optional USB Type-C Policy Controller for Turing RTX 20xx VirtualLink GPUs
    if sys.has_ppc_hw {
        install_optional_inf_group(
            ops,
            pkg_root,
            "PPC",
            &meta.ppc_infs,
            &windows_inf_dir,
            &pnputil,
            meta,
            &mut txn,
            &mut reboot_required,
            &mut warnings,
            &mut installed,
            &mut on_crt,
            "PPC",
            "PPC",
            None,
            false,
            "NVIDIA USB-C PPC (VirtualLink)".to_string(),
        );
    }

    // Step 7: HDAudio driver + extension INFs (if selected and folder exists)
    if opts.install_hdaudio {
        on_progress(64, tr("[7/10] Установка аудиодрайвера NVIDIA HD Audio...", "[7/10] Installing NVIDIA HD Audio driver..."));
        let default_hda = ["nvhda.inf".to_string()];
        let hda_infs = if meta.hdaudio_infs.is_empty() { &default_hda[..] } else { meta.hdaudio_infs.as_slice() };
        install_optional_inf_group(
            ops,
            pkg_root,
            "HDAudio",
            hda_infs,
            &windows_inf_dir,
            &pnputil,
            meta,
            &mut txn,
            &mut reboot_required,
            &mut warnings,
            &mut installed,
            &mut on_crt,
            "HDAudio",
            "HDA",
            Some(&meta.hdaudio_version),
            true,
            format!("NVIDIA HD Audio {}", meta.hdaudio_version),
        );
    }

    // Step 8: NVIDIA PhysX (files + WOW6432Node & Native64 registry + PATH)
    if opts.install_physx && ops.path_is_file(&pkg_root.join("PhysX").join("physx_manifest.json")) {
        on_progress(75, tr("[8/10] Установка NVIDIA PhysX (32+64 реестр)...", "[8/10] Installing NVIDIA PhysX (x86+x64 registry)..."));
        on_crt("PHX.UNINST:OLD_MSI");
        let (phx_cnt, phx_msi_reboot) = match physx_manifest::install_with_ops(ops, pkg_root) {
            Ok(c) => c,
            Err(e) => {
                rollback_with_ngx(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut on_crt);
                return Err(e);
            }
        };
        if phx_msi_reboot {
            reboot_required = true;
        }
        txn.undo_ops.push(UndoOp::UninstallPhysx(Some(pkg_root.to_path_buf())));
        on_crt(&format!("PHX.STAGE:{phx_cnt}_FILES"));
        installed.push(format!("NVIDIA PhysX {}", meta.physx_version));
        on_crt(&format!("PHX.REG:x86+x64+PATH[{}]", meta.physx_version));
    }

    // Optional: NVIDIA Profile Inspector + Start Menu shortcut under NVIDIA Corporation
    if opts.install_nvpi && ops.path_is_file(&pkg_root.join("NVProfileInspector").join("nvidiaProfileInspector.exe")) {
        on_progress(83, tr("Установка NVIDIA Profile Inspector...", "Installing NVIDIA Profile Inspector..."));
        let nvpi_dst = ops.program_files_64().join("NVIDIA Corporation").join("Profile Inspector");
        push_dir_backup_undo(ops, &nvpi_dst, "nvidiaProfileInspector.exe", "ofd_nvpi_bak", &mut txn);
        if let Err(e) = install_nvpi_tool_with_ops(ops, pkg_root, meta, &mut on_crt) {
            rollback_with_ngx(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut on_crt);
            return Err(e);
        }
        installed.push(format!("NVIDIA Profile Inspector v{}", meta.nvpi_version));
    }

    // Step 9: Visual C++ Runtime + Windows Update driver policy + ARP registration
    if opts.install_vcpp && (!sys.vc_x64_ok || !sys.vc_x86_ok) {
        on_progress(86, tr("[9/10] Установка Visual C++ Runtime...", "[9/10] Installing Visual C++ Runtime..."));
    }
    if opts.install_vcpp {
        on_crt(&format!("VC++.CHK:{}", meta.vcpp_version));
        if post_install::install_vcpp_runtimes(ops, pkg_root, meta, sys, &mut warnings) {
            reboot_required = true;
        }
        on_crt("VC++.DONE[OK]");
    }

    let app_dir = ops.program_files_64().join(ofd_core::constants::APP_DIR_NAME);
    let had_existing_ofd = ops.reg_key_exists(ARP_KEY_PATH, RegView::Native64)
        || ops.path_is_file(&app_dir.join(ofd_core::constants::UNINSTALLER_EXE));
    let prev_arp_wu_applied = ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64);
    let prev_cert_thumb = ops.reg_read_string(ARP_KEY_PATH, "CertThumbprint", RegView::Native64);
    let prev_cert_mask = ops.reg_read_dword(ARP_KEY_PATH, "CertAddedMask", RegView::Native64);
    if !had_existing_ofd {
        txn.undo_ops.push(UndoOp::RemoveDirAll(app_dir));
        txn.undo_ops.push(UndoOp::DeleteRegTree(ARP_KEY_PATH.to_string(), RegView::Native64));
    } else {
        txn.undo_ops.push(UndoOp::RestoreRegDword {
            key: ARP_KEY_PATH.to_string(),
            value_name: "BlockWuApplied".to_string(),
            prev: prev_arp_wu_applied,
            view: RegView::Native64,
        });
        txn.undo_ops.push(UndoOp::RestoreRegDword {
            key: ARP_KEY_PATH.to_string(),
            value_name: "CertAddedMask".to_string(),
            prev: prev_cert_mask,
            view: RegView::Native64,
        });
    }

    let was_wu_blocked = ops.reg_read_dword(ARP_KEY_PATH, "BlockWuApplied", RegView::Native64) == Some(1);
    if opts.block_wu {
        if had_existing_ofd {
            for val_name in ["PrevExcludeWUDrivers", "PrevSearchOrderConfig"] {
                let prev_snap = ops.reg_read_dword(ARP_KEY_PATH, val_name, RegView::Native64);
                txn.undo_ops.push(UndoOp::RestoreRegDword {
                    key: ARP_KEY_PATH.to_string(),
                    value_name: val_name.to_string(),
                    prev: prev_snap,
                    view: RegView::Native64,
                });
            }
        }
        let (prev_excl, prev_search) = cleanup::apply_wu_driver_block(ops, &mut warnings);
        txn.undo_ops.push(UndoOp::RestoreWuPolicySnapshot { prev_excl, prev_search });
        on_crt("POLICY:WU_DRV_BLOCK=1");
    } else if was_wu_blocked {
        let wu_pol = r"HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate";
        let drv_search = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching";
        let cur_excl = ops.reg_read_dword(wu_pol, "ExcludeWUDriversInQualityUpdate", RegView::Native64).unwrap_or(u32::MAX);
        let cur_search = ops.reg_read_dword(drv_search, "SearchOrderConfig", RegView::Native64).unwrap_or(u32::MAX);
        txn.undo_ops.push(UndoOp::RestoreWuPolicySnapshot { prev_excl: cur_excl, prev_search: cur_search });
        restore_wu_driver_policy_with_ops(ops);
        on_crt("POLICY:WU_DRV_BLOCK=0");
    }

    // Step 9: Deploy Classic Win32 NVIDIA Control Panel strictly before finalizing ARP / uninstaller.exe
    // so an NVCPL failure rolls back cleanly without clobbering an existing installation's uninstaller/ARP.
    if opts.install_nvcpl && ops.path_is_dir(&pkg_root.join("Display.NVCPL")) {
        on_progress(90, tr("[9/10] Установка классической Панели управления NVIDIA...", "[9/10] Installing classic NVIDIA Control Panel..."));
        let nvcpl_src = pkg_root.join("Display.NVCPL");
        if let Err(e) = validate_nvcpl_required_files(ops, &nvcpl_src, meta) {
            rollback_with_ngx(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut on_crt);
            return Err(e);
        }
        let nvcpl_dst = ops.program_files_64().join("NVIDIA Corporation").join("Control Panel Client");
        if !push_dir_backup_undo(ops, &nvcpl_dst, "nvcplui.exe", "ofd_nvcpl_bak", &mut txn) {
            txn.undo_ops.push(UndoOp::DeleteRegTree(
                r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\nvcplui.exe".to_string(),
                RegView::Native64,
            ));
            txn.undo_ops.push(UndoOp::DeleteRegTree(
                r"HKLM\SOFTWARE\Classes\DesktopBackground\Shell\NvControlPanel".to_string(),
                RegView::Native64,
            ));
        }
        if let Err(e) = install_win32_nvcpl_with_ops(ops, pkg_root, meta, &mut on_crt) {
            rollback_with_ngx(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut on_crt);
            return Err(e);
        }
        installed.push(tr("Панель управления NVIDIA (Win32)", "NVIDIA Control Panel (Win32)").to_string());
    } else if ops.reg_key_exists(
        r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem",
        RegView::Native64,
    ) {
        let (active_ok, _) = ops.active_nvidia_display_state();
        let _ = nvcpl::ensure_nvdisplay_container_started(ops, active_ok, &mut on_crt);
    }

    let effective_cert_mask = match (prev_cert_thumb.as_deref(), cert_thumbprint.as_deref(), prev_cert_mask) {
        (Some(pt), Some(ct), Some(pm)) if pt.eq_ignore_ascii_case(ct) => pm | cert_added_mask,
        _ => cert_added_mask,
    };

    on_progress(97, tr("[10/10] Регистрация OpenFrankenDriver...", "[10/10] Registering OpenFrankenDriver..."));
    if let Err(e) = post_install::register_arp_and_uninstaller(
        ops,
        pkg_root,
        meta,
        opts,
        !(sys.vc_x64_ok && sys.vc_x86_ok),
        cert_thumbprint.as_deref(),
        Some(effective_cert_mask),
    ) {
        rollback_with_ngx(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut on_crt);
        return Err(e);
    }
    on_crt("UNINST.COPY:uninstaller.exe");
    on_crt("ARP.REG:OpenFrankenDriver");

    post_install::finish_ngx_update_bg(ops, ngx_bg_task.take(), &mut on_crt);
    txn.commit(ops);
    if had_existing_ofd {
        if let (Some(pt), Some(pm)) = (prev_cert_thumb.as_deref(), prev_cert_mask) {
            if pm != 0 && !pt.is_empty() && !cert_thumbprint.as_deref().is_some_and(|ct| ct.eq_ignore_ascii_case(pt)) {
                cleanup_rotated_certs(ops, &certutil, pt, pm);
            }
        }
    }

    let gpu_stats = ops.check_nvidia_gpu_devnode_status();
    if gpu_stats.is_empty() {
        ops.log_line("Post-install GPU check: no active PCI\\VEN_10DE Display devnode found (offline/no-GPU).");
        on_crt("DEV_STATUS:OFFLINE[0x0]");
    } else {
        for (inst, st, prob) in &gpu_stats {
            ops.log_line(&format!("Post-install GPU check: {inst} -> Status=0x{st:08X}, Problem={prob}"));
            if *prob == 14 {
                reboot_required = true;
            } else if *prob == 22 {
                // Intentionally disabled GPU (CM_PROB_DISABLED) is non-fatal.
            } else if *prob != 0 {
                warnings.push(format!(
                    "{} {inst} -> Windows Error {prob}",
                    tr("Устройство вернуло код состояния", "Device reported status")
                ));
            }
        }
        let max_prob = gpu_stats.iter().map(|(_, _, p)| if *p == 22 { 0 } else { *p }).max().unwrap_or(0);
        let tag = if max_prob == 0 { "RUNNING" } else if max_prob == 14 { "REBOOT" } else { "WARN" };
        on_crt(&format!("DEV_STATUS=0x{max_prob:X}[{tag}]"));
    }

    on_progress(100, tr("Установка завершена.", "Installation complete."));

    Ok(InstallReport {
        reboot_required,
        installed_components: installed,
        warnings,
        log_path: ops.log_file_path(),
    })
}

/// Schedule deletion of an SFX-created unpack directory (and empty parent) on setup.exe exit.
/// Strictly requires `.ofd_sfx_unpack` marker so user-extracted folders are never wiped!
pub fn schedule_temp_unpack_cleanup_if_sfx(pkg_root: &Path, on_reboot: bool) {
    if !pkg_root.join(ofd_core::constants::SFX_UNPACK_MARKER).is_file() {
        return;
    }
    if on_reboot {
        win32::schedule_dir_delete_on_reboot(pkg_root, true);
    } else {
        win32::schedule_dir_self_cleanup(pkg_root, true);
    }
}
