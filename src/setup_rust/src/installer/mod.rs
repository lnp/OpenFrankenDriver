//! Full driver installation pipeline reproducing all verified NVIDIA NVI / Ext phases.
//! Decoupled from Win32 side-effects via `SystemOps` with transactional `InstallTxn` rollback.

pub(crate) mod cleanup;
mod nvcpl;
mod post_install;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::gpu::{PackageMeta, SystemSummary};
use crate::i18n::tr;
use crate::ofb_archive::UnpackShared;
use crate::physx_manifest;
use crate::sys_ops::{ARP_KEY_PATH, LiveWin32Ops, SystemOps};
use crate::win32::{self, RegView};

pub use cleanup::restore_wu_driver_policy_with_ops;
pub(crate) use nvcpl::NVTWEAK_REG_KEYS;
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
    pub eac_compat: bool,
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
            eac_compat: false,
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
        store: String,
        thumbprint: String,
    },
    RemoveWhqlCatalog {
        cat_name: String,
    },
    DeleteRegTree(String, RegView),
    RestoreRegDword {
        key: String,
        value_name: String,
        prev: Option<u32>,
        view: RegView,
    },
    RestoreRegString {
        key: String,
        value_name: String,
        prev: Option<String>,
        view: RegView,
    },
    RemoveDirAll(PathBuf),
    RemoveFile(PathBuf),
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
    let req_list: Vec<&str> = if meta.nvcpl_required_files.is_empty() {
        vec!["nvcplui.exe"]
    } else {
        meta.nvcpl_required_files.iter().map(String::as_str).collect()
    };
    let missing_req: Vec<&str> = req_list
        .into_iter()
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

fn validate_core_inputs(ops: &dyn SystemOps, pkg_root: &Path, meta: &PackageMeta, opts: &InstallOptions) -> Result<(), String> {
    if opts.install_nvcpl && ops.path_is_dir(&pkg_root.join("Display.NVCPL")) {
        validate_nvcpl_required_files(ops, &pkg_root.join("Display.NVCPL"), meta)?;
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

fn validate_physx_inputs(ops: &dyn SystemOps, pkg_root: &Path, opts: &InstallOptions) -> Result<(), String> {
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
    Ok(())
}

fn validate_package_inputs(ops: &dyn SystemOps, pkg_root: &Path, meta: &PackageMeta, opts: &InstallOptions) -> Result<(), String> {
    validate_core_inputs(ops, pkg_root, meta, opts)?;
    validate_physx_inputs(ops, pkg_root, opts)?;
    Ok(())
}

struct InstallTxn {
    backup_dir: Option<PathBuf>,
    prior_display_store_infs: Vec<PathBuf>,
    new_oems: Vec<String>,
    preserve_display_on_rollback: bool,
    restart_container_on_rollback: bool,
    display_undo_floor: usize,
    undo_ops: Vec<UndoOp>,
    committed: bool,
}

impl InstallTxn {
    fn new() -> Self {
        Self {
            backup_dir: None,
            prior_display_store_infs: Vec::new(),
            new_oems: Vec::new(),
            preserve_display_on_rollback: false,
            restart_container_on_rollback: false,
            display_undo_floor: 0,
            undo_ops: Vec::new(),
            committed: false,
        }
    }

    fn mark_clean_display_preserved(&mut self) {
        self.preserve_display_on_rollback = true;
        self.display_undo_floor = self.undo_ops.len();
    }

    fn rollback(&mut self, ops: &dyn SystemOps, pnputil: &Path) {
        if self.committed {
            return;
        }
        ops.log_line("=== Transaction Rollback Started ===");
        let undo_floor = if self.preserve_display_on_rollback {
            self.display_undo_floor
        } else {
            0
        };
        while self.undo_ops.len() > undo_floor {
            let Some(op) = self.undo_ops.pop() else {
                break;
            };
            match op {
                UndoOp::DeleteCert { store, thumbprint } => {
                    let _ = ops.delete_cert_from_store(&store, &thumbprint);
                }
                UndoOp::RemoveWhqlCatalog { cat_name } => {
                    let _ = ops.remove_whql_catalog(&cat_name);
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
                UndoOp::RestoreRegString { key, value_name, prev, view } => match prev {
                    Some(val) => {
                        let _ = ops.reg_set_string(&key, &value_name, &val, view);
                    }
                    None => ops.reg_delete_value(&key, &value_name, view),
                },
                UndoOp::UninstallPhysx(root) => {
                    let _ = physx_manifest::uninstall_with_ops(ops, root.as_deref());
                }
                UndoOp::RemoveDirAll(d) => {
                    let _ = ops.remove_dir_all(&d);
                }
                UndoOp::RemoveFile(f) => {
                    let _ = ops.remove_file(&f);
                }
                UndoOp::RestoreDirBackup { bak_dir, dst_dir } => {
                    let _ = ops.remove_dir_all(&dst_dir);
                    let _ = copy_dir_files_recursive(ops, &bak_dir, &dst_dir);
                    let _ = ops.remove_dir_all(&bak_dir);
                }
            }
        }
        if self.preserve_display_on_rollback {
            if !self.new_oems.is_empty() {
                ops.log_line("Preserving verified display driver OEM(s) and certificates after late component failure (--clean already removed prior driver with no backup).");
            }
            self.backup_dir = None;
            self.new_oems.clear();
        } else if !self.new_oems.is_empty() || self.backup_dir.is_some() {
            post_install::rollback_new_oems_with_ops(
                ops,
                pnputil,
                &self.new_oems,
                self.backup_dir.as_deref(),
                &self.prior_display_store_infs,
            );
            self.backup_dir = None;
            self.new_oems.clear();
        }
        if self.restart_container_on_rollback {
            let _ = ops.start_service("NVDisplay.ContainerLocalSystem", 12_000);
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

fn eac_whql_cat_alias(driver_version: &str) -> String {
    let digits: String = driver_version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if digits.is_empty() {
        "ofd_whql_orig.cat".to_string()
    } else {
        format!("ofd_whql_{digits}.cat")
    }
}

struct EacCatalogSwapGuard<'a> {
    ops: &'a dyn SystemOps,
    target_cat: PathBuf,
    backup_cat: PathBuf,
    active: bool,
}

impl<'a> EacCatalogSwapGuard<'a> {
    fn swap_in(ops: &'a dyn SystemOps, eac_cat: &Path, target_cat: &Path) -> Result<Self, String> {
        let backup_cat = ops.temp_dir().join(format!("ofd_cat_bak_{}.cat", ops.pid()));
        if ops.path_is_file(target_cat) {
            ops.copy_file(target_cat, &backup_cat)?;
        }
        if let Err(e) = ops.copy_file(eac_cat, target_cat) {
            if ops.path_is_file(&backup_cat) {
                let _ = ops.remove_file(&backup_cat);
            }
            return Err(e);
        }
        Ok(Self {
            ops,
            target_cat: target_cat.to_path_buf(),
            backup_cat,
            active: true,
        })
    }
}

impl Drop for EacCatalogSwapGuard<'_> {
    fn drop(&mut self) {
        if self.active && self.ops.path_is_file(&self.backup_cat) {
            let _ = self.ops.copy_file(&self.backup_cat, &self.target_cat);
            let _ = self.ops.remove_file(&self.backup_cat);
            self.active = false;
        }
    }
}

fn is_direct_upgrade_install(meta: &PackageMeta, sys: &SystemSummary, opts: &InstallOptions) -> bool {
    if opts.clean_install || opts.eac_compat {
        return false;
    }
    let Some(active_drv) = sys.current_driver_version.as_deref() else {
        return false;
    };
    // Prefer authoritative OpenFrankenDriver ARP version when no foreign driver is active,
    // so hotfix downgrades (e.g. 625.14.1 over 625.14.2) are not misclassified as upgrades.
    let active_ver = if !sys.foreign_nvidia_detected {
        sys.openfranken_installed_version.as_deref().unwrap_or(active_drv)
    } else {
        active_drv
    };
    match crate::gpu::compare_nvidia_versions(&meta.driver_version, active_ver) {
        Some(std::cmp::Ordering::Greater) => true,
        Some(std::cmp::Ordering::Equal) => sys
            .openfranken_installed_version
            .as_deref()
            .is_some_and(|v| crate::gpu::nvidia_versions_match(v, &meta.driver_version)),
        _ => false,
    }
}

fn newly_added_nvidia_oems(
    ops: &dyn SystemOps,
    windows_inf_dir: &Path,
    before_infs: &std::collections::BTreeSet<String>,
    pnp_out: &str,
    meta: &PackageMeta,
) -> Vec<String> {
    let diff: Vec<String> = ops
        .snapshot_oem_infs(windows_inf_dir)
        .difference(before_infs)
        .cloned()
        .collect();
    if diff.is_empty() {
        return Vec::new();
    }
    let published = crate::gpu::extract_oem_infs_from_output(pnp_out);
    let mut out = Vec::with_capacity(diff.len());
    let mut unresolved = Vec::new();
    for oem in diff {
        if published.iter().any(|p| p.eq_ignore_ascii_case(&oem)) {
            out.push(oem);
            continue;
        }
        if let Ok(bytes) = ops.read_bytes(&windows_inf_dir.join(&oem)) {
            if crate::gpu::is_nvidia_inf_bytes(&bytes, false, &meta.inf_markers_all) {
                out.push(oem);
            }
        } else {
            unresolved.push(oem);
        }
    }
    if !unresolved.is_empty() {
        let nv_all = ops.find_nvidia_oem_infs(windows_inf_dir, &meta.inf_markers_all);
        for oem in unresolved {
            if nv_all.iter().any(|nv| nv.eq_ignore_ascii_case(&oem)) {
                out.push(oem);
            }
        }
    }
    out
}

fn copy_dir_files_recursive(ops: &dyn SystemOps, src: &Path, dst: &Path) -> Result<usize, String> {
    ops.create_dir_all(dst)?;
    let mut copied = 0usize;
    for p in ops.list_dir_paths(src) {
        let Some(name) = p.file_name() else {
            continue;
        };
        let target = dst.join(name);
        if ops.path_is_dir(&p) {
            copied += copy_dir_files_recursive(ops, &p, &target)?;
        } else if ops.path_is_file(&p) {
            ops.copy_file(&p, &target)?;
            copied += 1;
        }
    }
    Ok(copied)
}

fn push_dir_backup_undo(
    ops: &dyn SystemOps,
    dst_dir: &Path,
    key_file: &str,
    bak_prefix: &str,
    txn: &mut InstallTxn,
) -> Result<bool, String> {
    let had_existing = ops.path_is_file(&dst_dir.join(key_file));
    if !had_existing {
        txn.undo_ops.push(UndoOp::RemoveDirAll(dst_dir.to_path_buf()));
        return Ok(false);
    }
    let bak_dir = ops.temp_dir().join(format!("{bak_prefix}_{}", ops.pid()));
    let _ = ops.remove_dir_all(&bak_dir);
    match copy_dir_files_recursive(ops, dst_dir, &bak_dir) {
        Ok(copied) if copied > 0 => {
            txn.undo_ops.push(UndoOp::RestoreDirBackup {
                bak_dir,
                dst_dir: dst_dir.to_path_buf(),
            });
            Ok(true)
        }
        Ok(_) => {
            let _ = ops.remove_dir_all(&bak_dir);
            Ok(true)
        }
        Err(e) => {
            let _ = ops.remove_dir_all(&bak_dir);
            Err(format!("Failed to backup {} before overwrite: {e}", dst_dir.display()))
        }
    }
}

fn rollback_with_bg<G: FnMut(&str)>(
    ops: &dyn SystemOps,
    pnputil: &Path,
    txn: &mut InstallTxn,
    ngx_bg_task: &mut Option<crate::sys_ops::BgCmd>,
    vcpp_bg_task: &mut Option<post_install::VcppBgTask>,
    warnings: &mut Vec<String>,
    on_crt: &mut G,
) {
    // Restore display driver, registry, and component backups first so a slow/hung 180s VC++ task never blocks rollback.
    txn.rollback(ops, pnputil);
    let _ = post_install::finish_vcpp_runtime_bg(vcpp_bg_task.take(), warnings);
    post_install::finish_ngx_update_bg(ops, ngx_bg_task.take(), on_crt);
}

fn cleanup_rotated_certs(ops: &dyn SystemOps, old_thumb: &str, old_mask: u32) {
    for (idx, store) in ["Root", "CA", "TrustedPublisher"].iter().enumerate() {
        if (old_mask & (1u32 << idx)) != 0 {
            let _ = ops.delete_cert_from_store(store, old_thumb);
        }
    }
}

fn import_package_certs(
    ops: &dyn SystemOps,
    cer_path: &Path,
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
        match ops.import_cert_to_store(store, cer_path, thumb_opt) {
            Ok(newly_added) => {
                on_crt(&format!("CERT[{store}]=0x0"));
                if newly_added {
                    cert_added_mask |= 1u32 << idx;
                    if let Some(thumb) = thumb_opt {
                        txn.undo_ops.push(UndoOp::DeleteCert {
                            store: store.to_string(),
                            thumbprint: thumb.to_string(),
                        });
                    }
                }
            }
            Err(e) => {
                on_crt(&format!("CERT[{store}]=ERR"));
                let msg = format!(
                    "{} ({store}): {e}",
                    tr("Не удалось импортировать сертификат", "Certificate import failed")
                );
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
    escalate_reboot_on_3010: bool,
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
                    if escalate_reboot_on_3010 {
                        *reboot_required = true;
                        on_crt(&format!("{crt_prefix}.OK[REBOOT]"));
                    } else {
                        ops.log_line(&format!(
                            "{log_prefix} {inf_name} returned 3010 (device busy / CR_REMOVE_VETOED); deferred until next reboot because display driver is active."
                        ));
                        warnings.push(format!(
                            "{installed_label} ({inf_name}): {}",
                            tr(
                                "полностью активируется после следующей перезагрузки Windows (видеодрайвер уже работает)",
                                "will finish activating on the next Windows reboot (display driver is already active)",
                            )
                        ));
                        on_crt(&format!("{crt_prefix}.OK[DEFER_REBOOT]"));
                    }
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

pub fn run_install_with_unpack<F, G>(
    pkg_root: &Path,
    meta: &PackageMeta,
    sys: &SystemSummary,
    opts: &InstallOptions,
    unpack: Option<Arc<UnpackShared>>,
    on_progress: F,
    on_crt: G,
) -> Result<InstallReport, String>
where
    F: FnMut(u32, &str),
    G: FnMut(&str),
{
    run_install_with_ops_and_unpack(&LiveWin32Ops, pkg_root, meta, sys, opts, unpack, on_progress, on_crt)
}

pub fn run_install_with_ops<F, G>(
    ops: &dyn SystemOps,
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
    run_install_with_ops_and_unpack(ops, pkg_root, meta, sys, opts, None, on_progress, on_crt)
}

fn run_install_with_ops_and_unpack<F, G>(
    ops: &dyn SystemOps,
    pkg_root: &Path,
    meta: &PackageMeta,
    sys: &SystemSummary,
    opts: &InstallOptions,
    unpack: Option<Arc<UnpackShared>>,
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

    let install_t0 = std::time::Instant::now();
    let mut reboot_required = false;
    let mut installed = Vec::new();
    let mut warnings = Vec::new();
    let mut txn = InstallTxn::new();
    let sys32 = ops.system_directory();
    let windows_inf_dir = ops.windows_inf_dir();
    let pnputil = sys32.join("pnputil.exe");

    ops.log_line(&format!(
        "=== Starting OpenFrankenDriver {} install (nvcpl={}, hdaudio={}, physx={}, vcpp={}, nvpi={}, clean={}, block_wu={}, eac={}) ===",
        meta.driver_version, opts.install_nvcpl, opts.install_hdaudio, opts.install_physx, opts.install_vcpp, opts.install_nvpi, opts.clean_install, opts.block_wu, opts.eac_compat
    ));
    let (os_build, _, sb) = ops.read_windows_diag_info();
    let sb_s = sb.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string());
    on_crt(&format!("SYS.INIT[{os_build}] SB={sb_s} SAFE=0"));
    on_crt(&format!("PKG.VER={} VC64={} VC86={}", meta.driver_version, sys.vc_x64_ok as u8, sys.vc_x86_ok as u8));
    for h in sys.hwids.iter().take(4) {
        on_crt(&format!("ENUM:{h}"));
    }

    // Pre-validate read-only package inputs BEFORE stopping active services/containers or making any changes.
    if let Some(ref u) = unpack {
        if !opts.install_physx {
            u.skip_physx.store(true, Ordering::Release);
        }
        if !opts.install_vcpp || (sys.vc_x64_ok && sys.vc_x86_ok) {
            u.skip_vcpp.store(true, Ordering::Release);
        }
        if !u.core_done.load(Ordering::Acquire) {
            on_crt("UNPACK.CORE:WAIT");
            let mut last_log_pct: u32 = 999;
            u.wait_core(|pct, done_b, tot_b| {
                let mb_done = done_b / (1024 * 1024);
                let mb_tot = (tot_b / (1024 * 1024)).max(1);
                let msg = if crate::i18n::is_ru() {
                    format!("[0/10] Распаковка файлов драйвера ({pct}% · {mb_done}/{mb_tot} МБ)...")
                } else {
                    format!("[0/10] Unpacking driver files ({pct}% · {mb_done}/{mb_tot} MB)...")
                };
                on_progress((pct * 4 / 100).max(1), &msg);
                if last_log_pct == 999 || pct.saturating_sub(last_log_pct) >= 25 {
                    last_log_pct = pct;
                    on_crt(&format!("UNPACK:{pct}%[{mb_done}/{mb_tot}M]"));
                }
            })?;
            on_crt("UNPACK.CORE:OK");
        } else if let Some(err) = u.take_error() {
            return Err(err);
        }
    }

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
    let eac_pair = if opts.eac_compat {
        let whql_fn = meta.eac_whql_catalog_file.trim();
        let disp_fn = meta.eac_display_catalog_file.trim();
        if whql_fn.is_empty() || disp_fn.is_empty() {
            return Err(tr(
                "Режим совместимости с EAC недоступен в этом пакете (отсутствуют метаданные каталогов).",
                "EAC compatibility mode is unavailable in this package (missing catalog metadata).",
            ).to_string());
        }
        let franken_dir = pkg_root.join("FrankenDriver");
        let eac_whql_path = franken_dir.join(whql_fn);
        let eac_disp_path = franken_dir.join(disp_fn);
        if !ops.path_is_file(&eac_whql_path) || !ops.path_is_file(&eac_disp_path) {
            return Err(tr(
                "В пакете отсутствуют файлы каталогов для режима совместимости с EAC.",
                "EAC compatibility catalog files are missing from the package.",
            ).to_string());
        }
        if let Err(e) = ops.verify_package_cert(&cer, &eac_disp_path) {
            on_crt("CERT:EAC_MISMATCH");
            return Err(format!(
                "{}: {e}",
                tr("Проверка EAC-каталога не пройдена", "EAC catalog verification failed")
            ));
        }
        Some((eac_whql_path, eac_disp_path))
    } else {
        None
    };
    let prev_eac_whql_cat = ops
        .reg_read_string(ARP_KEY_PATH, "EacWhqlCatalogName", RegView::Native64)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut active_eac_whql_cat: Option<String> = None;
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
    if unpack.is_some() {
        validate_core_inputs(ops, pkg_root, meta, opts)?;
    } else {
        validate_package_inputs(ops, pkg_root, meta, opts)?;
    }

    // Step 1: Stop active tray/CPL/container processes & services (non-destructive until package stage succeeds!)
    txn.restart_container_on_rollback = ops.is_service_running("NVDisplay.ContainerLocalSystem");
    on_progress(5, tr("[1/10] Подготовка системы и остановка служб...", "[1/10] Preparing system & stopping active services..."));
    cleanup::stop_processes_and_services_pre_stage(ops, meta, opts.clean_install, &mut on_crt);

    // Step 2: Import validated FrankenDriver.cer natively via crypt32 into Root, CA, TrustedPublisher
    on_progress(12, tr("[2/10] Импорт сертификата подписи каталога...", "[2/10] Importing catalog signing certificate..."));
    let thumb_opt = cert_thumbprint.as_deref().filter(|t| !t.is_empty());
    let cert_added_mask = import_package_certs(
        ops,
        &cer,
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
    let _eac_cat_guard = if let Some((ref eac_whql_path, ref eac_disp_path)) = eac_pair {
        let alias = eac_whql_cat_alias(&meta.driver_version);
        let registered = match ops.register_whql_catalog(eac_whql_path, &alias) {
            Ok(nm) => nm,
            Err(e) => {
                on_crt("EAC.WHQL_CAT:ERR");
                txn.rollback(ops, &pnputil);
                return Err(format!(
                    "{}: {e}",
                    tr("Не удалось зарегистрировать WHQL-каталог для EAC", "Failed to register WHQL catalog for EAC")
                ));
            }
        };
        let existed_same = prev_eac_whql_cat
            .as_deref()
            .is_some_and(|p| p.eq_ignore_ascii_case(&registered));
        if !existed_same {
            txn.undo_ops.push(UndoOp::RemoveWhqlCatalog { cat_name: registered.clone() });
        }
        active_eac_whql_cat = Some(registered.clone());
        on_crt(&format!("EAC.WHQL_CAT:OK[{registered}]"));
        let guard = match EacCatalogSwapGuard::swap_in(ops, eac_disp_path, &catalog_path) {
            Ok(g) => g,
            Err(e) => {
                on_crt("EAC.CAT_SWAP:ERR");
                txn.rollback(ops, &pnputil);
                return Err(format!(
                    "{}: {e}",
                    tr("Не удалось подготовить EAC-каталог Display.Driver", "Failed to prepare EAC Display.Driver catalog")
                ));
            }
        };
        on_crt("EAC.MODE=ON");
        Some(guard)
    } else {
        None
    };

    let pre_done_ms = install_t0.elapsed().as_millis();
    on_progress(24, tr("[4/10] Проверка и подготовка пакета видеодрайвера (stage)...", "[4/10] Verifying & staging display driver package..."));
    on_crt(&format!("MATCH.INF=>{inf_name}"));

    let prior_display_oems = ops.find_nvidia_display_oem_infs(&windows_inf_dir, &meta.inf_markers_display);
    let before_infs = ops.snapshot_oem_infs(&windows_inf_dir);
    let inf_arg = target_inf.to_string_lossy().into_owned();
    let mut stage_out = String::new();
    let mut keep_staged_infs: Vec<String> = Vec::new();
    let need_pre_purge = !prior_display_oems.is_empty() && !is_direct_upgrade_install(meta, sys, opts);
    if need_pre_purge {
        let stage_timeout_ms = if opts.eac_compat { 600_000 } else { 120_000 };
        if opts.eac_compat {
            on_progress(25, tr(
                "[4/10] Подготовка EAC: нажмите «Всё равно установить» в окне Windows...",
                "[4/10] EAC setup: click 'Install this driver software anyway' in Windows Security...",
            ));
            on_crt("EAC.HINT:CLICK_INSTALL_ANYWAY");
        }
        let (stage_rc, out, stage_timed_out) = match cleanup::run_pnputil_with_ticks(
            ops,
            &pnputil,
            &["/add-driver", &inf_arg],
            stage_timeout_ms,
            "PNP.STAGE",
            "pnputil stage",
            &mut on_crt,
        ) {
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
            return Err(format!(
                "{} ({}s).",
                tr("pnputil /add-driver (stage) превысил таймаут", "pnputil exceeded the timeout while staging the driver package"),
                stage_timeout_ms / 1000
            ));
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

        if opts.clean_install {
            // New package is already staged & validated and the user requested Clean Install; skip slow >2GB export-driver copy.
            ops.log_line("Clean Install: skipping prior display OEM backup export (pnputil /export-driver).");
            on_crt("BACKUP:SKIP_CLEAN");
        } else {
            // Export existing Display OEM(s) to a temporary rollback backup BEFORE replacing Display OEMs (downgrade / same-version / non-clean foreign replace).
            let has_unkept_prior = prior_display_oems
                .iter()
                .any(|oem| !keep_staged_infs.iter().any(|k| k.eq_ignore_ascii_case(oem)));
            if has_unkept_prior {
                on_progress(28, tr("[4/10] Резервная копия прежнего драйвера (rollback)...", "[4/10] Exporting previous driver backup (rollback)..."));
                txn.backup_dir = post_install::backup_existing_display_oems(
                    ops,
                    &pnputil,
                    &prior_display_oems,
                    &keep_staged_infs,
                    &mut on_crt,
                );
                if txn.backup_dir.is_some() {
                    on_crt("BACKUP:OLD_DRV[OK]");
                } else {
                    on_crt("BACKUP:OLD_DRV[ERR]");
                    txn.rollback(ops, &pnputil);
                    return Err(tr(
                        "Не удалось экспортировать резервную копию прежнего видеодрайвера (pnputil /export-driver). Установка прервана до удаления текущего драйвера.",
                        "Failed to export backup of previous display driver (pnputil /export-driver). Aborted before removing the active driver.",
                    ).to_string());
                }
            }
        }
    } else if !prior_display_oems.is_empty() {
        txn.prior_display_store_infs = prior_display_oems
            .iter()
            .map(|prior| {
                let win_inf = windows_inf_dir.join(prior);
                ops.resolve_driver_store_inf_path(&win_inf.to_string_lossy())
                    .unwrap_or(win_inf)
            })
            .collect();
        on_crt("PNP.STAGE:SKIP_UPGRADE");
    } else {
        on_crt("PNP.STAGE:SKIP_CLEAN");
    }
    let stage_done_ms = install_t0.elapsed().as_millis();

    if opts.clean_install {
        // Inputs were pre-validated above; uninstall legacy NVIDIA VulkanRT BEFORE purge / pnputil /install so it cannot delete the new vulkan-1.dll.
        cleanup::uninstall_legacy_nvidia_vulkan_rt(ops);
    }

    // Step 5: Replace Display OEM only when needed (downgrade/clean/unknown) and run /install; defer cleanup until display confirm succeeds!
    let purge_reboot_pending = if need_pre_purge {
        on_progress(32, tr("[5/10] Удаление прежнего видеодрайвера (pnputil)...", "[5/10] Removing previous display driver (pnputil)..."));
        let p_reb = cleanup::purge_nvidia_oem_list(ops, &pnputil, &prior_display_oems, &keep_staged_infs, &mut on_crt);
        if p_reb {
            reboot_required = true;
        }
        on_progress(40, tr("[5/10] Установка видеодрайвера NVIDIA (pnputil)...", "[5/10] Installing NVIDIA Display Driver (pnputil)..."));
        p_reb
    } else {
        on_progress(32, tr("[5/10] Установка видеодрайвера NVIDIA (pnputil)...", "[5/10] Installing NVIDIA Display Driver (pnputil)..."));
        false
    };

    if opts.eac_compat && !need_pre_purge {
        on_progress(32, tr(
            "[5/10] Установка EAC: нажмите «Всё равно установить» в окне Windows...",
            "[5/10] EAC install: click 'Install this driver software anyway' in Windows Security...",
        ));
        on_crt("EAC.HINT:CLICK_INSTALL_ANYWAY");
    }
    on_crt("PNP.ADD:/install");
    let (pnp_rc, pnp_out, pnp_timed_out) = match cleanup::run_pnputil_with_ticks(
        ops,
        &pnputil,
        &["/add-driver", &inf_arg, "/install"],
        600_000,
        "PNP.INSTALL",
        "pnputil",
        &mut on_crt,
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
        259 => ops.log_line("Warning: pnputil /add-driver /install returned 259 (ERROR_NO_MORE_ITEMS)."),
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
    if active_oems.is_empty() {
        active_oems = crate::gpu::extract_oem_infs_from_output(&combined_pnp_out);
    }
    let oem_label = active_oems.first().map(|s| s.as_str()).unwrap_or("nv_dispi");
    let pnp_disp_done_ms = install_t0.elapsed().as_millis();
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
        pnp_rc == 259,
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
    let mut physx_msi_uninstalled_codes: Vec<String> = Vec::new();
    let mut physx_msi_handled_early = false;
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
        let (msi_rb, codes) = cleanup::cleanup_existing_driver_after_stage(ops, pkg_root, meta, &mut on_crt);
        if msi_rb {
            reboot_required = true;
        }
        physx_msi_uninstalled_codes = codes;
        let _ = ops.remove_phantom_nvidia_devices();
    } else {
        cleanup::cleanup_legacy_and_caches(ops, meta, false);
        on_crt("CACHE.PURGE:NV+GL");
    }

    if opts.install_nvcpl {
        let mut policy_changed = false;
        for nvtweak_key in NVTWEAK_REG_KEYS {
            let prev = ops.reg_read_dword(nvtweak_key, "EnableNvcplUIOnDCH", RegView::Native64);
            if prev != Some(1) {
                policy_changed = true;
            }
            txn.undo_ops.push(UndoOp::RestoreRegDword {
                key: nvtweak_key.to_string(),
                value_name: "EnableNvcplUIOnDCH".to_string(),
                prev,
                view: RegView::Native64,
            });
        }
        for flag in &meta.nvcpl_reg_startup_flags {
            let startup_key = format!(r"HKLM\SYSTEM\CurrentControlSet\Services\nvlddmkm\Parameters\Global\Startup\{flag}");
            let prev_flag = ops.reg_read_dword(&startup_key, "", RegView::Native64);
            if prev_flag != Some(1) {
                policy_changed = true;
            }
            if !ops.reg_key_exists(&startup_key, RegView::Native64) {
                txn.undo_ops.push(UndoOp::DeleteRegTree(startup_key, RegView::Native64));
            } else if prev_flag != Some(1) {
                txn.undo_ops.push(UndoOp::RestoreRegDword {
                    key: startup_key,
                    value_name: String::new(),
                    prev: prev_flag,
                    view: RegView::Native64,
                });
            }
        }
        if !need_pre_purge && policy_changed && ops.is_service_running("NVDisplay.ContainerLocalSystem") {
            ops.log_line("Direct upgrade enabled NVCPL policy flags while NVDisplay.ContainerLocalSystem was already running; stopping container so Step 9 reloads policies.");
            ops.stop_service("NVDisplay.ContainerLocalSystem", 18_000);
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

    if opts.clean_install {
        txn.mark_clean_display_preserved();
    }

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

    // Overlap VC++ x64 (or x86 directly when x64 is already present) BEFORE PPC/HDAudio/PhysX file copy/NVPI,
    // running any legacy PhysX MSI uninstall beforehand so two MSI/Burn transactions never contend for _MSIExecute.
    let post_disp_done_ms = install_t0.elapsed().as_millis();
    let mut vcpp_bg_task: Option<post_install::VcppBgTask> = None;
    let physx_group_has_files = unpack
        .as_ref()
        .is_none_or(|u| u.group_bytes[crate::ofb_archive::GROUP_PHYSX as usize] > 0 && !u.skip_physx.load(Ordering::Acquire));
    let mut physx_manifest_checked = false;
    let mut physx_manifest_present = false;
    let mut physx_msi_reboot_early = false;
    let mut physx_prevalidated = false;
    let mut vcpp_x86_spawned_early = false;
    if opts.install_vcpp {
        if let Some(ref u) = unpack {
            if !u.skip_vcpp.load(Ordering::Acquire) {
                if let Err(e) = u.wait_vcpp() {
                    rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
                    return Err(e);
                }
            }
        }
        on_crt(&format!("VC++.CHK:{}", meta.vcpp_version));
        let need_early_vcpp = !sys.vc_x64_ok || !sys.vc_x86_ok;
        if !opts.clean_install && need_early_vcpp && opts.install_physx && physx_group_has_files {
            if let Some(ref u) = unpack {
                if let Err(e) = u.wait_physx() {
                    rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
                    return Err(e);
                }
                on_crt("UNPACK.PHX:OK");
            }
            physx_manifest_checked = true;
            physx_manifest_present = ops.path_is_file(&pkg_root.join("PhysX").join("physx_manifest.json"));
            if physx_manifest_present {
                if let Err(e) = validate_physx_inputs(ops, pkg_root, opts) {
                    rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
                    return Err(e);
                }
                physx_prevalidated = true;
                on_crt("PHX.UNINST:OLD_MSI");
                match physx_manifest::uninstall_legacy_msi_with_ops(ops, pkg_root) {
                    Ok(msi_rb) => {
                        physx_msi_handled_early = true;
                        physx_msi_reboot_early = msi_rb;
                    }
                    Err(e) => {
                        rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
                        return Err(e);
                    }
                }
            }
        }
        if !sys.vc_x64_ok {
            vcpp_bg_task = post_install::spawn_vcpp_runtime_bg(ops, pkg_root, &meta.vcpp_x64_exe, false, meta);
        } else {
            let _ = post_install::spawn_vcpp_runtime_bg(ops, pkg_root, &meta.vcpp_x64_exe, true, meta);
            if !sys.vc_x86_ok {
                vcpp_bg_task = post_install::spawn_vcpp_runtime_bg(ops, pkg_root, &meta.vcpp_x86_exe, false, meta);
                vcpp_x86_spawned_early = vcpp_bg_task.is_some();
            }
        }
    }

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
            false,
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
            false,
            &mut warnings,
            &mut installed,
            &mut on_crt,
            "HDAudio",
            "HDA",
            Some(&meta.hdaudio_version),
            !opts.clean_install,
            format!("NVIDIA HD Audio {}", meta.hdaudio_version),
        );
    }

    // Step 8: NVIDIA PhysX (files + WOW6432Node & Native64 registry + PATH)
    if opts.install_physx && physx_group_has_files {
        if !physx_prevalidated {
            if let Some(ref u) = unpack {
                if let Err(e) = u.wait_physx() {
                    rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
                    return Err(e);
                }
                on_crt("UNPACK.PHX:OK");
            }
        }
        if !physx_manifest_checked {
            physx_manifest_present = ops.path_is_file(&pkg_root.join("PhysX").join("physx_manifest.json"));
        }
    }
    if physx_manifest_present {
        if !physx_prevalidated {
            if let Err(e) = validate_physx_inputs(ops, pkg_root, opts) {
                rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
                return Err(e);
            }
        }
        on_progress(75, tr("[8/10] Установка NVIDIA PhysX (32+64 реестр)...", "[8/10] Installing NVIDIA PhysX (x86+x64 registry)..."));
        if !physx_msi_handled_early {
            on_crt("PHX.UNINST:OLD_MSI");
        }
        let had_existing_physx = ops.path_is_dir(&physx_manifest::physx_install_root_with_ops(ops));
        if !had_existing_physx {
            txn.undo_ops.push(UndoOp::UninstallPhysx(Some(pkg_root.to_path_buf())));
        }
        let done_code_refs: Vec<&str> = physx_msi_uninstalled_codes.iter().map(String::as_str).collect();
        let (phx_cnt, phx_msi_reboot) = match physx_manifest::install_with_ops_ex(ops, pkg_root, !physx_msi_handled_early, &done_code_refs) {
            Ok(c) => c,
            Err(e) => {
                rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
                return Err(e);
            }
        };
        if phx_msi_reboot || physx_msi_reboot_early {
            reboot_required = true;
        }
        on_crt(&format!("PHX.STAGE:{phx_cnt}_FILES"));
        installed.push(format!("NVIDIA PhysX {}", meta.physx_version));
        on_crt(&format!("PHX.REG:x86+x64+PATH[{}]", meta.physx_version));
    }

    // Optional: NVIDIA Profile Inspector + Start Menu shortcut under NVIDIA Corporation
    if opts.install_nvpi && ops.path_is_file(&pkg_root.join("NVProfileInspector").join("nvidiaProfileInspector.exe")) {
        on_progress(83, tr("Установка NVIDIA Profile Inspector...", "Installing NVIDIA Profile Inspector..."));
        let nvpi_dst = ops.program_files_64().join("NVIDIA Corporation").join("Profile Inspector");
        let had_existing_nvpi = match push_dir_backup_undo(ops, &nvpi_dst, "nvidiaProfileInspector.exe", "ofd_nvpi_bak", &mut txn) {
            Ok(had) => had,
            Err(e) => {
                rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
                return Err(e);
            }
        };
        if !had_existing_nvpi {
            if let Some(programs) = ops.sh_folder_path(win32::CSIDL_COMMON_PROGRAMS) {
                let lnk = programs.join("NVIDIA Corporation").join("NVIDIA Profile Inspector.lnk");
                if !ops.path_is_file(&lnk) {
                    txn.undo_ops.push(UndoOp::RemoveFile(lnk));
                }
            }
        }
        if let Err(e) = install_nvpi_tool_with_ops(ops, pkg_root, meta, &mut on_crt) {
            rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
            return Err(e);
        }
        installed.push(format!("NVIDIA Profile Inspector v{}", meta.nvpi_version));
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
        txn.undo_ops.push(UndoOp::RestoreRegString {
            key: ARP_KEY_PATH.to_string(),
            value_name: "EacWhqlCatalogName".to_string(),
            prev: prev_eac_whql_cat.clone(),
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

    // Step 9: If VC++ x64 ran early, finish it before NVCPL/Container and then spawn VC++ x86;
    // if VC++ x86 was already spawned early (when x64 was preinstalled), keep it running concurrently through NVCPL + ARP.
    let hda_phx_done_ms = install_t0.elapsed().as_millis();
    if opts.install_vcpp && !vcpp_x86_spawned_early {
        if vcpp_bg_task.is_some() || !sys.vc_x86_ok {
            on_progress(86, tr("[9/10] Установка Visual C++ Runtime...", "[9/10] Installing Visual C++ Runtime..."));
        }
        if post_install::finish_vcpp_runtime_bg(vcpp_bg_task.take(), &mut warnings) {
            reboot_required = true;
        }
        vcpp_bg_task = post_install::spawn_vcpp_runtime_bg(ops, pkg_root, &meta.vcpp_x86_exe, sys.vc_x86_ok, meta);
    }

    if opts.install_nvcpl && ops.path_is_dir(&pkg_root.join("Display.NVCPL")) {
        on_progress(90, tr("[9/10] Установка классической Панели управления NVIDIA...", "[9/10] Installing classic NVIDIA Control Panel..."));
        let nvcpl_src = pkg_root.join("Display.NVCPL");
        if let Err(e) = validate_nvcpl_required_files(ops, &nvcpl_src, meta) {
            rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
            return Err(e);
        }
        let nvcpl_dst = ops.program_files_64().join("NVIDIA Corporation").join("Control Panel Client");
        let had_existing_nvcpl = match push_dir_backup_undo(ops, &nvcpl_dst, "nvcplui.exe", "ofd_nvcpl_bak", &mut txn) {
            Ok(had) => had,
            Err(e) => {
                rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
                return Err(e);
            }
        };
        if !had_existing_nvcpl {
            txn.undo_ops.push(UndoOp::DeleteRegTree(
                r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\nvcplui.exe".to_string(),
                RegView::Native64,
            ));
            txn.undo_ops.push(UndoOp::DeleteRegTree(
                r"HKLM\SOFTWARE\Classes\DesktopBackground\Shell\NvControlPanel".to_string(),
                RegView::Native64,
            ));
            if let Some(desktop) = ops.sh_folder_path(win32::CSIDL_COMMON_DESKTOPDIRECTORY) {
                let lnk = desktop.join("NVIDIA Control Panel.lnk");
                if !ops.path_is_file(&lnk) {
                    txn.undo_ops.push(UndoOp::RemoveFile(lnk));
                }
            }
            if let Some(programs) = ops.sh_folder_path(win32::CSIDL_COMMON_PROGRAMS) {
                let lnk = programs.join("NVIDIA Corporation").join("NVIDIA Control Panel.lnk");
                if !ops.path_is_file(&lnk) {
                    txn.undo_ops.push(UndoOp::RemoveFile(lnk));
                }
            }
        }
        if let Err(e) = nvcpl::install_win32_nvcpl_with_ops(ops, pkg_root, meta, &mut warnings, &mut on_crt) {
            rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
            return Err(e);
        }
        installed.push(tr("Панель управления NVIDIA (Win32)", "NVIDIA Control Panel (Win32)").to_string());
    } else if ops.reg_key_exists(
        r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem",
        RegView::Native64,
    ) {
        let (active_ok, _) = ops.active_nvidia_display_state();
        if !nvcpl::ensure_nvdisplay_container_started(ops, active_ok, &mut on_crt) && active_ok {
            let msg = tr(
                "Служба NVDisplay.ContainerLocalSystem не запустилась — Панель управления NVIDIA может потребовать перезагрузку.",
                "NVDisplay.ContainerLocalSystem failed to start; NVIDIA Control Panel may require a reboot.",
            );
            ops.log_line(&format!("WARNING: {msg}"));
            warnings.push(msg.to_string());
        }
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
        active_eac_whql_cat.as_deref(),
    ) {
        rollback_with_bg(ops, &pnputil, &mut txn, &mut ngx_bg_task, &mut vcpp_bg_task, &mut warnings, &mut on_crt);
        return Err(e);
    }
    on_crt("UNINST.COPY:uninstaller.exe");
    on_crt("ARP.REG:OpenFrankenDriver");

    if post_install::finish_vcpp_runtime_bg(vcpp_bg_task.take(), &mut warnings) {
        reboot_required = true;
    }
    if opts.install_vcpp {
        on_crt("VC++.DONE[OK]");
    }
    post_install::finish_ngx_update_bg(ops, ngx_bg_task.take(), &mut on_crt);
    if !opts.clean_install {
        let _ = cleanup::cleanup_official_arp_entries(ops, meta, false);
        on_crt("ARP.CLEAN:CONFLICTS");
    }
    if !opts.clean_install && !need_pre_purge && !prior_display_oems.is_empty() && !active_oems.is_empty() {
        if install_step_reboot_pending {
            ops.log_line(&format!(
                "Deferring post-upgrade removal of prior display OEM(s) {:?}: reboot is pending (3010) and old driver may remain bound until reboot.",
                prior_display_oems
            ));
        } else {
            let mut keep_after_install = keep_staged_infs.clone();
            for o in &active_oems {
                if !keep_after_install.iter().any(|x| x.eq_ignore_ascii_case(o)) {
                    keep_after_install.push(o.clone());
                }
            }
            if cleanup::purge_nvidia_oem_list(ops, &pnputil, &prior_display_oems, &keep_after_install, &mut on_crt) {
                reboot_required = true;
            }
        }
    }
    txn.commit(ops);
    if let Some(ref old_whql_cat) = prev_eac_whql_cat {
        let keep_old = active_eac_whql_cat
            .as_deref()
            .is_some_and(|cur| cur.eq_ignore_ascii_case(old_whql_cat));
        if !keep_old {
            let _ = ops.remove_whql_catalog(old_whql_cat);
            on_crt(&format!("EAC.WHQL_CAT.CLEAN[{old_whql_cat}]"));
        }
    }
    if had_existing_ofd {
        if let (Some(pt), Some(pm)) = (prev_cert_thumb.as_deref(), prev_cert_mask) {
            if pm != 0 && !pt.is_empty() && !cert_thumbprint.as_deref().is_some_and(|ct| ct.eq_ignore_ascii_case(pt)) {
                cleanup_rotated_certs(ops, pt, pm);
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

    let total_done_ms = install_t0.elapsed().as_millis();
    if let Some(ref u) = unpack {
        if let Ok(g) = u.timings_line.lock() {
            if let Some(ref tl) = *g {
                ops.log_line(tl);
            }
        }
    }
    ops.log_line(&format!(
        "Setup timings: pre={}ms stage={}ms pnp_disp={}ms post_disp={}ms hda_phx={}ms nvcpl_arp={}ms total={}ms",
        pre_done_ms,
        stage_done_ms.saturating_sub(pre_done_ms),
        pnp_disp_done_ms.saturating_sub(stage_done_ms),
        post_disp_done_ms.saturating_sub(pnp_disp_done_ms),
        hda_phx_done_ms.saturating_sub(post_disp_done_ms),
        total_done_ms.saturating_sub(hda_phx_done_ms),
        total_done_ms,
    ));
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
