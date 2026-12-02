//! GPU detection, INF selection, VC++ Runtime checks, and package metadata loading.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::json_mini;
use crate::win32::{self, RegView};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentSizesMb {
    pub physx: u64,
    pub hdaudio: u64,
    pub nvcpl: u64,
    pub vcpp: u64,
    pub nvpi: u64,
}

impl Default for ComponentSizesMb {
    fn default() -> Self {
        Self {
            physx: 140,
            hdaudio: 20,
            nvcpl: 25,
            vcpp: 40,
            nvpi: 2,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PackageMeta {
    pub driver_version: String,
    pub physx_version: String,
    pub hdaudio_version: String,
    pub nvpi_version: String,
    pub estimated_mb: u64,
    pub vcpp_version: String,
    pub vcpp_min_build: u32,
    pub vcpp_x64_exe: String,
    pub vcpp_x86_exe: String,
    pub display_inf: String,
    pub catalog_file: String,
    pub nvcpl_files: Vec<String>,
    pub nvcpl_required_files: Vec<String>,
    pub nvcpl_store_pfn: String,
    pub nvcpl_reg_startup_flags: Vec<String>,
    pub hdaudio_infs: Vec<String>,
    pub ppc_infs: Vec<String>,
    pub official_arp_prefix: String,
    pub official_arp_conflict_suffixes: Vec<String>,
    pub nvpi_files: Vec<String>,
    pub disable_load_services: Vec<String>,
    pub display_verify_files: Vec<String>,
    pub ppc_device_ids: Vec<String>,
    pub clean_processes: Vec<String>,
    pub clean_services: Vec<String>,
    pub ngx_model_subdirs: Vec<String>,
    pub dangling_root_devices: Vec<String>,
    pub inf_markers_display: Vec<String>,
    pub inf_markers_all: Vec<String>,
    pub component_sizes_mb: ComponentSizesMb,
    pub mutant_hwids: Vec<String>,
}

fn default_str_vec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

fn parse_str_array_with_default(v: &json_mini::JsonValue, key: &str, fallback: &[String]) -> Vec<String> {
    if let Some(arr) = v.get(key).and_then(|x| x.as_arr()) {
        return arr
            .iter()
            .filter_map(|x| x.as_str().map(str::trim))
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect();
    }
    fallback.to_vec()
}

fn parse_non_empty_str_array(v: &json_mini::JsonValue, key: &str, fallback: &[String]) -> Vec<String> {
    let parsed = parse_str_array_with_default(v, key, fallback);
    if parsed.is_empty() {
        fallback.to_vec()
    } else {
        parsed
    }
}

fn parse_non_empty_str(v: &json_mini::JsonValue, key: &str, fallback: &str) -> String {
    v.get_str(key)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

impl Default for PackageMeta {
    fn default() -> Self {
        Self {
            driver_version: "0.00".to_string(),
            physx_version: String::new(),
            hdaudio_version: String::new(),
            nvpi_version: String::new(),
            estimated_mb: 500,
            vcpp_version: String::new(),
            vcpp_min_build: 1,
            vcpp_x64_exe: String::new(),
            vcpp_x86_exe: String::new(),
            display_inf: "nv_dispi.inf".to_string(),
            catalog_file: "nv_disp.cat".to_string(),
            nvcpl_files: default_str_vec(&[
                "nvcplui.exe",
                "nvcpluir.dll",
                "NvGpuUtilization.exe",
                "nvImage.dll",
                "EULA.txt",
            ]),
            nvcpl_required_files: default_str_vec(&["nvcplui.exe", "nvcpluir.dll"]),
            nvcpl_store_pfn: "NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj".to_string(),
            nvcpl_reg_startup_flags: default_str_vec(&[
                "RemoveControlPanelClient",
                "RemoveControlPanelClientr",
                "ShowStoreNvcplNotification",
                "ShowStoreNvcplUpgradeNotification",
            ]),
            hdaudio_infs: Vec::new(),
            ppc_infs: default_str_vec(&["nvppc.inf"]),
            official_arp_prefix: String::new(),
            official_arp_conflict_suffixes: Vec::new(),
            nvpi_files: Vec::new(),
            disable_load_services: default_str_vec(&[
                r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem\Parameters\LocalSystem\_nvtopps",
                r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem\Parameters\LocalSystem\NvTopps",
                r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem\Parameters\LocalSystem\_DisplayDriverRAS",
                r"HKLM\SYSTEM\CurrentControlSet\Services\NVDisplay.ContainerLocalSystem\Parameters\Session\NvProfileUpdaterPlugin",
            ]),
            display_verify_files: default_str_vec(&["nvinfo.pb", "nvapi64.dll"]),
            ppc_device_ids: Vec::new(),
            clean_processes: Vec::new(),
            clean_services: Vec::new(),
            ngx_model_subdirs: Vec::new(),
            dangling_root_devices: Vec::new(),
            inf_markers_display: Vec::new(),
            inf_markers_all: Vec::new(),
            component_sizes_mb: ComponentSizesMb::default(),
            mutant_hwids: Vec::new(),
        }
    }
}

/// Parse `Showcase/package_meta.json` (or sibling `package_meta.json` in installed `uninstaller.exe` dir).
/// Fails explicitly if missing or malformed so installs never silently drop `mutant_hwids` or version metadata.
pub fn try_load_package_meta(pkg_root: &Path) -> Result<PackageMeta, String> {
    let showcase_p = pkg_root.join("Showcase").join("package_meta.json");
    let local_p = pkg_root.join("package_meta.json");
    let p = if showcase_p.is_file() {
        showcase_p
    } else if local_p.is_file() {
        local_p
    } else {
        return Err(format!("package_meta.json not found under {}", pkg_root.display()));
    };

    let txt = fs::read_to_string(&p)
        .map_err(|e| format!("Failed to read {}: {e}", p.display()))?;
    parse_package_meta_json_str(&txt, &p.display().to_string())
}

/// Parse raw `package_meta.json` JSON text (usable via virtual `SystemOps` without host filesystem I/O).
pub fn parse_package_meta_json_str(txt: &str, src_label: &str) -> Result<PackageMeta, String> {
    let def = PackageMeta::default();
    let v = json_mini::parse(txt)
        .map_err(|e| format!("Failed to parse {src_label}: {e}"))?;

    let driver_version = v
        .get_str("driver_version")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{src_label}: missing non-empty 'driver_version'"))?
        .to_string();

    let mut sizes = ComponentSizesMb::default();
    if let Some(sz) = v.get("component_sizes_mb") {
        sizes.physx = sz.get("physx").and_then(|n| n.as_i64()).unwrap_or(sizes.physx as i64).max(0) as u64;
        sizes.hdaudio = sz.get("hdaudio").and_then(|n| n.as_i64()).unwrap_or(sizes.hdaudio as i64).max(0) as u64;
        sizes.nvcpl = sz.get("nvcpl").and_then(|n| n.as_i64()).unwrap_or(sizes.nvcpl as i64).max(0) as u64;
        sizes.vcpp = sz.get("vcpp").and_then(|n| n.as_i64()).unwrap_or(sizes.vcpp as i64).max(0) as u64;
        sizes.nvpi = sz.get("nvpi").and_then(|n| n.as_i64()).unwrap_or(sizes.nvpi as i64).max(0) as u64;
    }
    let mutant_hwids = parse_str_array_with_default(&v, "mutant_hwids", &[]);
    let ppc_infs = if v.get("ppc_infs").and_then(|x| x.as_arr()).is_some() {
        parse_str_array_with_default(&v, "ppc_infs", &def.ppc_infs)
    } else if let Some(single) = v.get_str("ppc_inf").map(str::trim).filter(|s| !s.is_empty()) {
        vec![single.to_string()]
    } else {
        def.ppc_infs.clone()
    };

    Ok(PackageMeta {
        driver_version,
        physx_version: parse_non_empty_str(&v, "physx_version", &def.physx_version),
        hdaudio_version: parse_non_empty_str(&v, "hdaudio_version", &def.hdaudio_version),
        nvpi_version: parse_non_empty_str(&v, "nvpi_version", &def.nvpi_version),
        estimated_mb: v.get("estimated_mb").and_then(|n| n.as_i64()).unwrap_or(def.estimated_mb as i64).max(500) as u64,
        vcpp_version: parse_non_empty_str(&v, "vcpp_version", &def.vcpp_version),
        vcpp_min_build: v.get("vcpp_min_build").and_then(|n| n.as_i64()).unwrap_or(def.vcpp_min_build as i64).max(1) as u32,
        vcpp_x64_exe: parse_non_empty_str(&v, "vcpp_x64_exe", &def.vcpp_x64_exe),
        vcpp_x86_exe: parse_non_empty_str(&v, "vcpp_x86_exe", &def.vcpp_x86_exe),
        display_inf: parse_non_empty_str(&v, "display_inf", &def.display_inf),
        catalog_file: parse_non_empty_str(&v, "catalog_file", &def.catalog_file),
        nvcpl_files: parse_str_array_with_default(&v, "nvcpl_files", &def.nvcpl_files),
        nvcpl_required_files: parse_str_array_with_default(&v, "nvcpl_required_files", &def.nvcpl_required_files),
        nvcpl_store_pfn: parse_non_empty_str(&v, "nvcpl_store_pfn", &def.nvcpl_store_pfn),
        nvcpl_reg_startup_flags: parse_str_array_with_default(&v, "nvcpl_reg_startup_flags", &def.nvcpl_reg_startup_flags),
        hdaudio_infs: parse_str_array_with_default(&v, "hdaudio_infs", &def.hdaudio_infs),
        ppc_infs,
        official_arp_prefix: parse_non_empty_str(&v, "official_arp_prefix", &def.official_arp_prefix),
        official_arp_conflict_suffixes: parse_str_array_with_default(
            &v,
            "official_arp_conflict_suffixes",
            &def.official_arp_conflict_suffixes,
        ),
        nvpi_files: parse_str_array_with_default(&v, "nvpi_files", &def.nvpi_files),
        disable_load_services: parse_str_array_with_default(&v, "disable_load_services", &def.disable_load_services),
        display_verify_files: parse_str_array_with_default(&v, "display_verify_files", &def.display_verify_files),
        ppc_device_ids: parse_non_empty_str_array(&v, "ppc_device_ids", &def.ppc_device_ids),
        clean_processes: parse_str_array_with_default(&v, "clean_processes", &def.clean_processes),
        clean_services: parse_str_array_with_default(&v, "clean_services", &def.clean_services),
        ngx_model_subdirs: parse_str_array_with_default(&v, "ngx_model_subdirs", &def.ngx_model_subdirs),
        dangling_root_devices: parse_str_array_with_default(&v, "dangling_root_devices", &def.dangling_root_devices),
        inf_markers_display: parse_str_array_with_default(&v, "inf_markers_display", &def.inf_markers_display),
        inf_markers_all: parse_str_array_with_default(&v, "inf_markers_all", &def.inf_markers_all),
        component_sizes_mb: sizes,
        mutant_hwids,
    })
}

impl PackageMeta {
    pub fn estimate_install_mb(&self, nvcpl: bool, hdaudio: bool, physx: bool, vcpp: bool, nvpi: bool) -> u64 {
        let mut total = self.estimated_mb;
        let c = &self.component_sizes_mb;
        if !physx {
            total = total.saturating_sub(c.physx);
        }
        if !hdaudio {
            total = total.saturating_sub(c.hdaudio);
        }
        if !nvcpl {
            total = total.saturating_sub(c.nvcpl);
        }
        if !vcpp {
            total = total.saturating_sub(c.vcpp);
        }
        if !nvpi {
            total = total.saturating_sub(c.nvpi);
        }
        total
    }
}

/// Best-effort loader used by uninstall/legacy paths (logs a warning before falling back to defaults).
pub fn load_package_meta(pkg_root: &Path) -> PackageMeta {
    match try_load_package_meta(pkg_root) {
        Ok(m) => m,
        Err(e) => {
            win32::log_line(&format!("WARNING: {e}; using compiled PackageMeta defaults."));
            PackageMeta::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct SystemSummary {
    pub gpu_names: Vec<String>,
    pub hwids: Vec<String>,
    pub has_ppc_hw: bool,
    pub current_driver_version: Option<String>,
    pub openfranken_installed_version: Option<String>,
    pub vc_x64_ok: bool,
    pub vc_x86_ok: bool,
}

pub fn detect_system_summary(meta: &PackageMeta) -> SystemSummary {
    let devs = win32::enum_pci_nvidia_devices(true);
    let mut gpu_names = Vec::new();
    let mut hwids = Vec::new();
    let mut has_ppc_hw = false;
    let mut current_ver: Option<String> = None;
    let ppc_ids_up: Vec<String> = meta.ppc_device_ids.iter().map(|s| s.to_ascii_uppercase()).collect();

    for dev in devs {
        for h in &dev.hwids {
            let up = h.to_ascii_uppercase();
            if ppc_ids_up.iter().any(|id| up.contains(id.as_str())) {
                has_ppc_hw = true;
            }
        }
        if !dev.is_display_gpu {
            continue;
        }
        if !dev.desc.is_empty() && !gpu_names.contains(&dev.desc) {
            gpu_names.push(dev.desc.clone());
        }
        for h in dev.hwids {
            if h.to_ascii_uppercase().contains("VEN_10DE") && !hwids.contains(&h) {
                hwids.push(h);
            }
        }
        if current_ver.is_none() && !dev.driver_key.is_empty() {
            let class_reg = format!(r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{}", dev.driver_key);
            let is_nv_provider = win32::reg_read_string(&class_reg, "ProviderName", RegView::Native64)
                .map(|p| p.to_ascii_uppercase().contains("NVIDIA"))
                .unwrap_or(false);
            if is_nv_provider {
                if let Some(raw) = win32::reg_read_string(&class_reg, "DriverVersion", RegView::Native64) {
                    current_ver = Some(format_nvidia_version(&raw));
                }
            }
        }
    }

    let of_ver = win32::reg_read_string(
        r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OpenFrankenDriver",
        "DisplayVersion",
        RegView::Native64,
    );

    SystemSummary {
        gpu_names,
        hwids,
        has_ppc_hw,
        current_driver_version: current_ver,
        openfranken_installed_version: of_ver,
        vc_x64_ok: is_vcpp_installed(r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X64", RegView::Native64, meta.vcpp_min_build),
        vc_x86_ok: is_vcpp_installed(r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X86", RegView::Wow32, meta.vcpp_min_build),
    }
}

/// Convert Windows DriverVersion (`32.0.16.2140`) to NVIDIA display version (`621.40`).
pub fn format_nvidia_version(raw: &str) -> String {
    let parts: Vec<&str> = raw.trim().split('.').collect();
    if parts.len() == 4 {
        let p3 = parts[2];
        let p4 = parts[3];
        if !p3.is_empty() && p4.len() == 4 && p3.chars().all(|c| c.is_ascii_digit()) && p4.chars().all(|c| c.is_ascii_digit()) {
            let digits = format!("{}{}", p3.chars().last().unwrap_or('0'), p4);
            if digits.len() == 5 {
                return format!("{}.{}", &digits[..3], &digits[3..]);
            }
        }
    }
    raw.to_string()
}

/// Compare two NVIDIA version strings while tolerating hotfix suffixes (e.g. `625.14` vs `625.14.1`)
/// because Windows registry `DriverVersion` only preserves 5 digits (`XXX.YY`).
pub fn nvidia_versions_match(active: &str, expected: &str) -> bool {
    let a = active.trim();
    let e = expected.trim();
    if a.eq_ignore_ascii_case(e) {
        return true;
    }
    let a_parts: Vec<&str> = a.split('.').filter(|p| !p.is_empty()).collect();
    let e_parts: Vec<&str> = e.split('.').filter(|p| !p.is_empty()).collect();
    if a_parts.len() >= 2
        && e_parts.len() >= 2
        && (a_parts.len() == 2 || e_parts.len() == 2)
        && a_parts[..2]
            .iter()
            .chain(e_parts[..2].iter())
            .all(|p| p.chars().all(|c| c.is_ascii_digit()))
    {
        return a_parts[0] == e_parts[0] && a_parts[1] == e_parts[1];
    }
    false
}

fn is_vcpp_installed(key: &str, view: RegView, min_build: u32) -> bool {
    if win32::reg_read_dword(key, "Installed", view) != Some(1) {
        return false;
    }
    win32::reg_read_dword(key, "Bld", view).unwrap_or(0) >= min_build
}

fn hwids_match_mutant_list(hwids: &[String], mutant_hwids: &[String]) -> bool {
    if mutant_hwids.is_empty() {
        return false;
    }
    let mutants: BTreeSet<String> = mutant_hwids
        .iter()
        .map(|m| {
            let up = m.trim().to_ascii_uppercase();
            up.split_once("&REV_").map(|(a, _)| a.to_string()).unwrap_or(up)
        })
        .collect();
    for h in hwids {
        let up = h.trim().to_ascii_uppercase();
        let base = up.split_once("&REV_").map(|(a, _)| a).unwrap_or(&up);
        if mutants.contains(base) || mutants.contains(&up) {
            return true;
        }
        // Support 2-part mutant entries (`PCI\VEN_10DE&DEV_XXXX`) matching 4-part host PCI HWIDs (`...&SUBSYS_...`)
        if let Some(two_part) = base.split("&SUBSYS_").next() {
            if mutants.contains(two_part) {
                return true;
            }
        }
    }
    false
}

/// Legacy test helper delegating to `select_display_inf_with_contracts` with default INF/catalog names.
#[cfg(test)]
pub fn select_display_inf(display_dir: &Path, hwids: &[String], mutant_hwids: &[String]) -> PathBuf {
    select_display_inf_with_contracts(display_dir, hwids, mutant_hwids, "nv_dispi.inf", "nv_disp.cat")
}

pub fn select_display_inf_with_contracts(
    display_dir: &Path,
    hwids: &[String],
    mutant_hwids: &[String],
    primary_inf: &str,
    catalog_file: &str,
) -> PathBuf {
    let primary_name = if primary_inf.trim().is_empty() { "nv_dispi.inf" } else { primary_inf.trim() };
    let catalog_name = if catalog_file.trim().is_empty() { "nv_disp.cat" } else { catalog_file.trim() };
    let primary = display_dir.join(primary_name);
    if hwids.is_empty() || !primary.is_file() {
        return primary;
    }

    let primary_score = inf_hwid_match_score(&primary, hwids);
    if hwids_match_mutant_list(hwids, mutant_hwids) && primary_score > 0 {
        win32::log_line(&format!("Detected mutant GPU HWID -> enforcing patched {primary_name} (RM1457588=1)."));
        return primary;
    }
    if primary_score >= 3 {
        return primary;
    }

    let mut best_oem: Option<(u8, PathBuf)> = None;
    if let Ok(entries) = fs::read_dir(display_dir) {
        let mut oems: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| {
                p.extension().and_then(|e| e.to_str()).map(|s| s.eq_ignore_ascii_case("inf")).unwrap_or(false)
                    && !p.file_name().and_then(|n| n.to_str()).map(|s| s.eq_ignore_ascii_case(primary_name)).unwrap_or(false)
            })
            .collect();
        oems.sort();
        for oem in oems {
            if !inf_uses_catalog(&oem, catalog_name) {
                continue;
            }
            let sc = inf_hwid_match_score(&oem, hwids);
            if sc > primary_score {
                if best_oem.as_ref().map(|(bsc, _)| sc > *bsc).unwrap_or(true) {
                    best_oem = Some((sc, oem));
                    if sc >= 3 {
                        break;
                    }
                }
            }
        }
    }
    if let Some((_, oem)) = best_oem {
        win32::log_line(&format!("Matched OEM INF instead of {primary_name}: {}", oem.display()));
        return oem;
    }
    primary
}

fn inf_uses_catalog(inf_path: &Path, catalog_name: &str) -> bool {
    let Ok(bytes) = fs::read(inf_path) else {
        return false;
    };
    let txt = decode_inf_text(&bytes).to_ascii_lowercase();
    let expected = catalog_name.to_ascii_lowercase();
    for line in txt.lines() {
        let clean = ofd_core::text::strip_inf_comment(line);
        if let Some((k, v)) = clean.split_once('=') {
            if k.trim().starts_with("catalogfile") && v.trim().trim_matches('"') == expected {
                return true;
            }
        }
    }
    false
}

pub fn decode_inf_text(bytes: &[u8]) -> String {
    ofd_core::text::decode_utf16le_or_utf8(bytes)
}

/// Returns match specificity score:
/// `3` = exact 4-part `VEN+DEV+SUBSYS` match, `2` = exact 2-part match, `1` = 2-part INF prefix for 4-part HWID, `0` = no match.
fn inf_hwid_match_score(inf_path: &Path, hwids: &[String]) -> u8 {
    let Ok(bytes) = fs::read(inf_path) else {
        return 0;
    };
    let text = decode_inf_text(&bytes).to_ascii_uppercase();
    let mut candidates: Vec<String> = Vec::with_capacity(hwids.len() * 2);
    for h in hwids {
        let up = h.to_ascii_uppercase();
        if let Some(pos) = up.find("&REV_") {
            let base = up[..pos].to_string();
            if !candidates.contains(&base) {
                candidates.push(base);
            }
        }
        if !candidates.contains(&up) {
            candidates.push(up);
        }
    }
    if candidates.is_empty() {
        return 0;
    }
    let has_subsys_in_hwids = candidates.iter().any(|c| c.contains("&SUBSYS_"));
    let mut best = 0u8;
    for raw_line in text.lines() {
        let line = ofd_core::text::strip_inf_comment(raw_line);
        if line.is_empty() || (line.starts_with('[') && line.ends_with(']')) {
            continue;
        }
        let Some((_, rhs)) = line.split_once('=') else {
            continue;
        };
        if !rhs.contains("VEN_10DE") {
            continue;
        }
        for tok in rhs.split(',').skip(1) {
            let clean_tok = tok.trim().trim_matches('"');
            if !clean_tok.starts_with("PCI\\VEN_10DE&DEV_") {
                continue;
            }
            let inf_has_subsys = clean_tok.contains("&SUBSYS_");
            for cand in &candidates {
                let cand_has_subsys = cand.contains("&SUBSYS_");
                let score = if clean_tok == cand {
                    if inf_has_subsys { 3 } else { 2 }
                } else if cand.starts_with(&format!("{clean_tok}&")) {
                    1
                } else if clean_tok.starts_with(&format!("{cand}&")) && (!has_subsys_in_hwids || !inf_has_subsys) && !cand_has_subsys {
                    1
                } else {
                    0
                };
                if score > best {
                    best = score;
                    if best >= 3 {
                        return best;
                    }
                }
            }
        }
    }
    best
}

#[cfg(test)]
fn inf_contains_any_hwid(inf_path: &Path, hwids: &[String]) -> bool {
    inf_hwid_match_score(inf_path, hwids) > 0
}

/// Snapshot all `oem*.inf` filenames currently inside `C:\Windows\INF`.
pub fn snapshot_oem_infs(windows_inf_dir: &Path) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    if let Ok(entries) = fs::read_dir(windows_inf_dir) {
        for ent in entries.flatten() {
            if let Some(name) = ent.file_name().to_str() {
                let low = name.to_ascii_lowercase();
                if low.starts_with("oem") && low.ends_with(".inf") {
                    set.insert(low);
                }
            }
        }
    }
    set
}

/// Extract language-independent `oem<digits>.inf` published names from `pnputil /add-driver` output.
pub fn extract_oem_infs_from_output(output: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in output.split(|c: char| !c.is_ascii_alphanumeric() && c != '.') {
        let low = tok.to_ascii_lowercase();
        if let Some(mid) = low.strip_prefix("oem").and_then(|s| s.strip_suffix(".inf")) {
            if !mid.is_empty() && mid.chars().all(|ch| ch.is_ascii_digit()) && !out.contains(&low) {
                out.push(low);
            }
        }
    }
    out
}

/// Find NVIDIA Display / HDAudio / PPC OEM INFs using profile-supplied INF markers (falling back to built-in markers when empty).
pub fn find_nvidia_oem_infs(windows_inf_dir: &Path, markers: &[String]) -> Vec<String> {
    find_matching_oem_infs(windows_inf_dir, false, markers)
}

/// Find ONLY NVIDIA Display OEM INFs using profile-supplied Display INF markers (falling back when empty).
pub fn find_nvidia_display_oem_infs(windows_inf_dir: &Path, markers: &[String]) -> Vec<String> {
    find_matching_oem_infs(windows_inf_dir, true, markers)
}

fn find_matching_oem_infs(windows_inf_dir: &Path, display_only: bool, markers: &[String]) -> Vec<String> {
    let mut matched = Vec::new();
    if let Ok(entries) = fs::read_dir(windows_inf_dir) {
        for ent in entries.flatten() {
            let p = ent.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let low = name.to_ascii_lowercase();
            if !(low.starts_with("oem") && low.ends_with(".inf")) {
                continue;
            }
            if is_nvidia_inf_with_markers(&p, display_only, markers) {
                matched.push(low);
            }
        }
    }
    matched.sort();
    matched
}

#[cfg(test)]
fn is_nvidia_inf(inf_path: &Path, display_only: bool) -> bool {
    is_nvidia_inf_with_markers(inf_path, display_only, &[])
}

fn is_nvidia_inf_with_markers(inf_path: &Path, display_only: bool, markers: &[String]) -> bool {
    let Ok(bytes) = fs::read(inf_path) else {
        return false;
    };
    is_nvidia_inf_bytes(&bytes, display_only, markers)
}

const DEFAULT_INF_MARKERS_DISPLAY: &[&str] = &["pci\\ven_10de", "nvlddmkm.sys", "nv_disp"];
const DEFAULT_INF_MARKERS_ALL: &[&str] = &[
    "pci\\ven_10de",
    "hdaudio\\func_01&ven_10de",
    "nvlddmkm.sys",
    "nvhda64v.sys",
    "nvvad64v.sys",
    "ucmcxucsinvppc.sys",
    "nv_disp.cat",
    "nvhda.cat",
    "nvvad.cat",
    "nvppc.cat",
    "nvcpl",
    "nvtopps",
    "nvmoduletracker",
    "nvvhci",
    "nv_dispwi",
];

fn matches_any_marker(txt: &str, markers: &[String], fallback: &[&str]) -> bool {
    if !markers.is_empty() {
        return markers
            .iter()
            .map(|m| m.trim().to_ascii_lowercase())
            .any(|m| !m.is_empty() && txt.contains(&m));
    }
    fallback.iter().any(|&m| txt.contains(m))
}

fn is_nvidia_inf_bytes(bytes: &[u8], display_only: bool, markers: &[String]) -> bool {
    let raw_txt = decode_inf_text(bytes).to_ascii_lowercase();
    // Strip `;` INF comments so third-party Display/Media INFs mentioning NVIDIA in comments are never deleted.
    let txt: String = raw_txt
        .lines()
        .map(ofd_core::text::strip_inf_comment)
        .collect::<Vec<_>>()
        .join("\n");

    let mut is_display_class = txt.contains("{4d36e968-e325-11ce-bfc1-08002be10318}");
    // Media (HDAudio/NVVAD), USB, UCM/UCSI (nvppc.inf), System, DCH Extension, or SoftwareComponent ClassGUIDs
    let mut is_aux_nv_class = txt.contains("{4d36e96c-e325-11ce-bfc1-08002be10318}")
        || txt.contains("{36fc9e60-c465-11cf-8056-444553540000}")
        || txt.contains("{d48179be-ec20-11d1-b6b8-00c04fa372a7}")
        || txt.contains("{4d36e97d-e325-11ce-bfc1-08002be10318}")
        || txt.contains("{e2f84ce7-8efa-411c-aa69-97454ca4cb57}")
        || txt.contains("{5c4c3332-344d-483c-8739-259e934c9cc8}");

    let mut in_strings = false;
    let mut strings_map: Vec<(&str, &str)> = Vec::new();
    let mut provider_vals: Vec<&str> = Vec::new();

    for line in txt.lines() {
        let trim = line.trim();
        if trim.is_empty() {
            continue;
        }
        if trim.starts_with('[') && trim.ends_with(']') {
            let sec = trim[1..trim.len() - 1].trim();
            in_strings = sec == "strings" || sec.starts_with("strings.");
            continue;
        }
        let Some((k_raw, v_raw)) = trim.split_once('=') else {
            continue;
        };
        let kl = k_raw.trim();
        let vl = v_raw.trim().trim_matches('"').trim();
        if in_strings {
            strings_map.push((kl, vl));
            continue;
        }
        if kl == "class" {
            if vl == "display" {
                is_display_class = true;
            } else if matches!(vl, "extension" | "softwarecomponent" | "media" | "usb" | "ucm" | "system") {
                is_aux_nv_class = true;
            }
        } else if kl == "provider" {
            provider_vals.push(vl);
        }
    }

    if display_only {
        if !is_display_class {
            return false;
        }
        return matches_any_marker(&txt, markers, DEFAULT_INF_MARKERS_DISPLAY);
    }

    if !(is_display_class || is_aux_nv_class) {
        return false;
    }
    let has_nvidia_provider = provider_vals.iter().any(|&p| {
        if p.contains("nvidia") {
            return true;
        }
        if p.starts_with('%') && p.ends_with('%') && p.len() >= 3 {
            let token = &p[1..p.len() - 1];
            return strings_map
                .iter()
                .any(|&(sk, sv)| sk == token && sv.contains("nvidia"));
        }
        false
    });
    has_nvidia_provider || matches_any_marker(&txt, markers, DEFAULT_INF_MARKERS_ALL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_driver_version_to_nvidia() {
        assert_eq!(format_nvidia_version("32.0.16.2140"), "621.40");
        assert_eq!(format_nvidia_version("32.0.15.6636"), "566.36");
    }

    #[test]
    fn decodes_utf16le_inf_headers() {
        let header = "; NVIDIA Windows 10\r\nClassGUID = {4D36E968-E325-11CE-BFC1-08002BE10318}\r\n";
        let mut raw = vec![0xFFu8, 0xFEu8];
        for u in header.encode_utf16() {
            raw.extend_from_slice(&u.to_le_bytes());
        }
        let decoded = decode_inf_text(&raw).to_ascii_lowercase();
        assert!(decoded.contains("nvidia"));
        assert!(decoded.contains("{4d36e968-e325-11ce-bfc1-08002be10318}"));
    }

    #[test]
    fn inf_diff_detects_new_oem() {
        let before: BTreeSet<String> = ["oem1.inf", "oem2.inf"].into_iter().map(String::from).collect();
        let after: BTreeSet<String> = ["oem1.inf", "oem2.inf", "oem42.inf"].into_iter().map(String::from).collect();
        let diff: Vec<String> = after.difference(&before).cloned().collect();
        assert_eq!(diff, vec!["oem42.inf"]);
        assert_eq!(
            extract_oem_infs_from_output("Опубликованное имя: oem42.inf\r\nPublished Name: OEM7.inf"),
            vec!["oem42.inf", "oem7.inf"]
        );
    }

    #[test]
    fn rejects_third_party_media_inf_mentioning_nvidia_in_comment() {
        let dir = std::env::temp_dir().join(format!("ofd_inf_flt_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let fake_third_party = dir.join("oem90.inf");
        fs::write(
            &fake_third_party,
            "; Works great with NVIDIA HDMI monitors\r\n[Version]\r\nClassGUID = {4D36E96C-E325-11CE-BFC1-08002BE10318}\r\nProvider = Realtek\r\n",
        ).unwrap();
        assert!(!is_nvidia_inf(&fake_third_party, false));

        let real_hda = dir.join("oem91.inf");
        fs::write(
            &real_hda,
            "[Version]\r\nClassGUID = {4D36E96C-E325-11CE-BFC1-08002BE10318}\r\nCatalogFile = nvhda.cat\r\n[Models]\r\nHDAUDIO\\FUNC_01&VEN_10DE&DEV_0099\r\n",
        ).unwrap();
        assert!(is_nvidia_inf(&real_hda, false));
        assert!(!is_nvidia_inf(&real_hda, true));

        let real_disp = dir.join("oem92.inf");
        fs::write(
            &real_disp,
            "[Version]\r\nClass = Display\r\nClassGUID = {4D36E968-E325-11CE-BFC1-08002BE10318}\r\nCatalogFile = NV_DISP.CAT\r\n[Models]\r\n%DEV% = Section001, PCI\\VEN_10DE&DEV_249D\r\n",
        ).unwrap();
        assert!(is_nvidia_inf(&real_disp, false));
        assert!(is_nvidia_inf(&real_disp, true));

        let commented = dir.join("fake_comment.inf");
        fs::write(
            &commented,
            "[Version]\r\nCatalogFile = other.cat\r\n; %GPU% = Section001, PCI\\VEN_10DE&DEV_2204\r\n",
        ).unwrap();
        assert!(!inf_contains_any_hwid(&commented, &["PCI\\VEN_10DE&DEV_2204".to_string()]));
        assert!(!inf_uses_catalog(&commented, "nv_disp.cat"));

        let valid_model = dir.join("valid_model.inf");
        fs::write(
            &valid_model,
            "[Version]\r\nCatalogFile = NV_DISP.CAT\r\n[NVIDIA_Devices]\r\n%DEV% = Section001, PCI\\VEN_10DE&DEV_2204&SUBSYS_123410DE\r\n",
        ).unwrap();
        assert!(inf_uses_catalog(&valid_model, "nv_disp.cat"));
        assert!(inf_contains_any_hwid(&valid_model, &["PCI\\VEN_10DE&DEV_2204&REV_A1".to_string()]));
        assert!(inf_contains_any_hwid(
            &real_disp,
            &["PCI\\VEN_10DE&DEV_249D&SUBSYS_123410DE&REV_A1".to_string()]
        ));
        assert!(!inf_contains_any_hwid(
            &valid_model,
            &["PCI\\VEN_10DE&DEV_2204&SUBSYS_999910DE".to_string()]
        ));

        let oem_dir = dir.join("oem_rank");
        fs::create_dir_all(&oem_dir).unwrap();
        fs::write(
            oem_dir.join("nv_dispi.inf"),
            "[Version]\r\nCatalogFile = nv_disp.cat\r\n[NVIDIA_Devices]\r\n%D% = Sec1, PCI\\VEN_10DE&DEV_2520\r\n",
        ).unwrap();
        fs::write(
            oem_dir.join("nvdm.inf"),
            "[Version]\r\nCatalogFile = nv_disp.cat\r\n[NVIDIA_Devices]\r\n%D% = Sec2, \"PCI\\VEN_10DE&DEV_2520&SUBSYS_12341028\"\r\n",
        ).unwrap();
        let picked = select_display_inf(&oem_dir, &["PCI\\VEN_10DE&DEV_2520&SUBSYS_12341028&REV_A1".to_string()], &[]);
        assert_eq!(picked.file_name().and_then(|n| n.to_str()), Some("nvdm.inf"));

        let picked_mutant = select_display_inf(
            &oem_dir,
            &["PCI\\VEN_10DE&DEV_2520&SUBSYS_12341028&REV_A1".to_string()],
            &["PCI\\VEN_10DE&DEV_2520&SUBSYS_12341028".to_string()],
        );
        assert_eq!(picked_mutant.file_name().and_then(|n| n.to_str()), Some("nv_dispi.inf"));

        let picked_mismatch = select_display_inf(
            &oem_dir,
            &[
                "PCI\\VEN_10DE&DEV_2520&SUBSYS_99999999&REV_A1".to_string(),
                "PCI\\VEN_10DE&DEV_2520".to_string(),
            ],
            &[],
        );
        assert_eq!(picked_mismatch.file_name().and_then(|n| n.to_str()), Some("nv_dispi.inf"));

        let meta_root = dir.join("meta_pkg");
        fs::create_dir_all(meta_root.join("Showcase")).unwrap();
        fs::write(
            meta_root.join("Showcase").join("package_meta.json"),
            r#"{
              "driver_version": "630.11",
              "vcpp_version": "14.44",
              "vcpp_min_build": 35111,
              "nvcpl_files": ["nvcplui.exe", "custom.dll"],
              "component_sizes_mb": { "physx": 150, "hdaudio": 22, "nvcpl": 30, "vcpp": 45, "nvpi": 3 },
              "mutant_hwids": ["PCI\\VEN_10DE&DEV_249D&SUBSYS_000010DE"]
            }"#,
        ).unwrap();
        let meta_loaded = load_package_meta(&meta_root);
        assert_eq!(meta_loaded.driver_version, "630.11");
        assert_eq!(meta_loaded.vcpp_version, "14.44");
        assert_eq!(meta_loaded.vcpp_min_build, 35111);
        assert_eq!(meta_loaded.nvcpl_files, vec!["nvcplui.exe", "custom.dll"]);
        assert_eq!(meta_loaded.component_sizes_mb.physx, 150);
        assert_eq!(meta_loaded.mutant_hwids, vec![r"PCI\VEN_10DE&DEV_249D&SUBSYS_000010DE"]);

        let ucm_ppc = dir.join("oem93.inf");
        fs::write(
            &ucm_ppc,
            "[Version]\r\nClassGUID = {d48179be-ec20-11d1-b6b8-00c04fa372a7}\r\nCatalogFile = nvppc.cat\r\n[Models]\r\nucmcxucsinvppc.sys\r\n",
        ).unwrap();
        assert!(is_nvidia_inf(&ucm_ppc, false));
        assert!(!is_nvidia_inf(&ucm_ppc, true));

        let sibling_dir = dir.join("uninst_pkg");
        fs::create_dir_all(&sibling_dir).unwrap();
        assert!(try_load_package_meta(&sibling_dir).is_err());
        fs::write(sibling_dir.join("package_meta.json"), "{ invalid json").unwrap();
        assert!(try_load_package_meta(&sibling_dir).is_err());
        fs::write(
            sibling_dir.join("package_meta.json"),
            r#"{"driver_version":"625.11","mutant_hwids":["PCI\\VEN_10DE&DEV_249D"]}"#,
        ).unwrap();
        let sib_loaded = try_load_package_meta(&sibling_dir).expect("sibling package_meta.json should load");
        assert_eq!(sib_loaded.driver_version, "625.11");
        assert_eq!(sib_loaded.mutant_hwids, vec![r"PCI\VEN_10DE&DEV_249D"]);

        let contract_dir = dir.join("contract_pkg");
        fs::create_dir_all(&contract_dir).unwrap();
        fs::write(
            contract_dir.join("package_meta.json"),
            r#"{
              "driver_version": "635.20",
              "nvcpl_required_files": ["nvcplui.exe", "nvcpl_new.dll"],
              "nvcpl_store_pfn": "NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj",
              "nvcpl_reg_startup_flags": ["CustomFlagA", "CustomFlagB"],
              "hdaudio_infs": ["nvhda.inf", "nvhda_ext.inf"],
              "ppc_inf": "nvppc_v2.inf",
              "official_arp_prefix": "{B2FE1952-CUSTOM-",
              "official_arp_conflict_suffixes": ["Display.Driver", "Display.Custom"],
              "clean_processes": ["ProcA.exe"],
              "clean_services": ["SvcA"],
              "ngx_model_subdirs": ["ngx_sub_0"],
              "dangling_root_devices": ["ROOT\\CUSTOM"],
              "inf_markers_display": ["nvfuture625.sys"],
              "inf_markers_all": ["nvfuture625.sys", "nvhda64v.sys"]
            }"#,
        ).unwrap();
        let contract = try_load_package_meta(&contract_dir).expect("contract package_meta.json should load");
        assert_eq!(contract.nvcpl_required_files, vec!["nvcplui.exe", "nvcpl_new.dll"]);
        assert_eq!(contract.nvcpl_store_pfn, "NVIDIACorp.NVIDIAControlPanel_56jybvy8sckqj");
        assert_eq!(contract.nvcpl_reg_startup_flags, vec!["CustomFlagA", "CustomFlagB"]);
        assert_eq!(contract.hdaudio_infs, vec!["nvhda.inf", "nvhda_ext.inf"]);
        assert_eq!(contract.ppc_infs, vec!["nvppc_v2.inf"]);
        assert_eq!(contract.official_arp_prefix, "{B2FE1952-CUSTOM-");
        assert_eq!(contract.official_arp_conflict_suffixes, vec!["Display.Driver", "Display.Custom"]);
        assert_eq!(contract.clean_processes, vec!["ProcA.exe"]);
        assert_eq!(contract.clean_services, vec!["SvcA"]);
        assert_eq!(contract.ngx_model_subdirs, vec!["ngx_sub_0"]);
        assert_eq!(contract.dangling_root_devices, vec![r"ROOT\CUSTOM"]);
        assert_eq!(contract.inf_markers_display, vec!["nvfuture625.sys"]);
        assert_eq!(contract.inf_markers_all, vec!["nvfuture625.sys", "nvhda64v.sys"]);

        assert!(
            parse_package_meta_json_str(r#"{"driver_version":""}"#, "empty_ver.json").is_err(),
            "empty driver_version must fail explicitly instead of silently falling back"
        );
        let explicit_empty_verify = parse_package_meta_json_str(
            r#"{"driver_version":"635.20","display_verify_files":[],"nvcpl_files":[],"nvcpl_required_files":[],"ppc_infs":["nvppc.inf","nvppc2.inf"]}"#,
            "explicit_empty.json",
        ).unwrap();
        assert!(explicit_empty_verify.display_verify_files.is_empty());
        assert_eq!(explicit_empty_verify.ppc_infs, vec!["nvppc.inf", "nvppc2.inf"]);
        assert!(explicit_empty_verify.nvcpl_files.is_empty());
        assert!(explicit_empty_verify.nvcpl_required_files.is_empty());
        let omitted_defaults = parse_package_meta_json_str(r#"{"driver_version":"635.20"}"#, "omitted.json").unwrap();
        assert_eq!(omitted_defaults.nvcpl_files, PackageMeta::default().nvcpl_files);
        assert_eq!(omitted_defaults.nvcpl_required_files, PackageMeta::default().nvcpl_required_files);
        assert!(is_nvidia_inf_bytes(b"[Version]\nClass = Extension\nProvider = %NVIDIA%\n", false, &[]));
        assert!(is_nvidia_inf_bytes(
            b"[Version]\nClass   =   Extension\nProvider = %NV_CUST%\n[Strings]\nNV_CUST = \"NVIDIA Corporation\"\n",
            false,
            &[],
        ));
        assert!(!is_nvidia_inf_bytes(
            b"[Version]\nClass = Extension\nProvider = %NV_CUST%\n[Strings]\nNV_CUST = \"Contoso\"\n",
            false,
            &[],
        ));
        assert!(is_nvidia_inf_bytes(
            b"[Version]\nClass = Display\n[Files]\nnvfuture625.sys\n",
            true,
            &["nvfuture625.sys".to_string()],
        ));
        assert!(!is_nvidia_inf_bytes(
            b"[Version]\nClass = Display\n[Files]\nother.sys\n",
            true,
            &["nvfuture625.sys".to_string()],
        ));
        assert!(nvidia_versions_match("625.14", "625.14.1"));
        assert!(!nvidia_versions_match("625.14.1", "625.14.2"));
        assert!(!nvidia_versions_match("566.36", "625.14"));

        let huge_inf = dir.join("huge_header.inf");
        let mut huge_bytes = vec![b';'; 70 * 1024];
        huge_bytes.extend_from_slice(b"\r\n[Version]\r\nCatalogFile.NTamd64 = nv_disp.cat\r\n");
        fs::write(&huge_inf, &huge_bytes).unwrap();
        assert!(inf_uses_catalog(&huge_inf, "nv_disp.cat"));

        assert!(!is_nvidia_inf_bytes(b"[Version]\nClass = Extension\nProvider = %MSFT%\n", false, &[]));

        assert!(hwids_match_mutant_list(
            &[r"PCI\VEN_10DE&DEV_249D&SUBSYS_888810DE&REV_A1".to_string()],
            &[r"PCI\VEN_10DE&DEV_249D".to_string()],
        ));

        let ext_inf = dir.join("oem94.inf");
        fs::write(
            &ext_inf,
            "[Version]\r\nClass = Extension\r\nClassGUID = {e2f84ce7-8efa-411c-aa69-97454ca4cb57}\r\n[Models]\r\nnvtopps.dll\r\n",
        ).unwrap();
        assert!(is_nvidia_inf(&ext_inf, false));
        assert!(!is_nvidia_inf(&ext_inf, true));

        let _ = fs::remove_dir_all(&dir);
    }
}
