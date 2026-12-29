//! Data-driven package metadata (`Showcase/package_meta.json`) parsing and loading,
//! backed by `data/build_profile.json` as the single source of truth for static defaults.

use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::OnceLock;

use crate::json_mini;
use crate::sys_ops::{LiveWin32Ops, SystemOps};

const EMBEDDED_BUILD_PROFILE_JSON: &str = include_str!("../../../data/build_profile.json");

struct EmbeddedProfileDefaults {
    meta: PackageMeta,
    physx_upgrade_codes: Vec<String>,
}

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
    pub eac_whql_catalog_file: String,
    pub eac_display_catalog_file: String,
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
    pub inf_bypass_markers: Vec<String>,
    pub component_sizes_mb: ComponentSizesMb,
    pub mutant_hwids: Vec<String>,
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

fn embedded_profile_defaults() -> &'static EmbeddedProfileDefaults {
    static CACHE: OnceLock<EmbeddedProfileDefaults> = OnceLock::new();
    CACHE.get_or_init(|| {
        let root = json_mini::parse(EMBEDDED_BUILD_PROFILE_JSON)
            .expect("embedded data/build_profile.json must be valid JSON");
        let nvcpl = root.get("nvcpl");
        let nvpi = root.get("nvpi");
        let vcpp = root.get("vcpp_defaults");
        let cleanup = root.get("cleanup");

        let meta = PackageMeta {
            driver_version: "0.00".to_string(),
            physx_version: String::new(),
            hdaudio_version: String::new(),
            nvpi_version: String::new(),
            estimated_mb: 500,
            vcpp_version: String::new(),
            vcpp_min_build: vcpp
                .and_then(|v| v.get("min_build"))
                .and_then(|n| n.as_i64())
                .unwrap_or(1)
                .max(1) as u32,
            vcpp_x64_exe: vcpp.map(|v| parse_non_empty_str(v, "x64_exe", "")).unwrap_or_default(),
            vcpp_x86_exe: vcpp.map(|v| parse_non_empty_str(v, "x86_exe", "")).unwrap_or_default(),
            display_inf: "nv_dispi.inf".to_string(),
            catalog_file: "nv_disp.cat".to_string(),
            eac_whql_catalog_file: String::new(),
            eac_display_catalog_file: String::new(),
            nvcpl_files: nvcpl
                .map(|v| parse_str_array_with_default(v, "files", &[]))
                .unwrap_or_default(),
            nvcpl_required_files: nvcpl
                .map(|v| parse_str_array_with_default(v, "required_files", &[]))
                .unwrap_or_default(),
            nvcpl_store_pfn: nvcpl
                .map(|v| parse_non_empty_str(v, "store_pfn", ""))
                .unwrap_or_default(),
            nvcpl_reg_startup_flags: nvcpl
                .map(|v| parse_str_array_with_default(v, "reg_startup_flags", &[]))
                .unwrap_or_default(),
            hdaudio_infs: Vec::new(),
            ppc_infs: vec!["nvppc.inf".to_string()],
            official_arp_prefix: parse_non_empty_str(&root, "official_arp_prefix", ""),
            official_arp_conflict_suffixes: parse_str_array_with_default(
                &root,
                "official_arp_conflict_suffixes",
                &[],
            ),
            nvpi_files: nvpi
                .map(|v| parse_str_array_with_default(v, "files", &[]))
                .unwrap_or_default(),
            disable_load_services: parse_str_array_with_default(&root, "disable_load_services", &[]),
            display_verify_files: parse_str_array_with_default(&root, "display_verify_files", &[]),
            ppc_device_ids: parse_str_array_with_default(&root, "ppc_device_ids", &[]),
            clean_processes: cleanup
                .map(|v| parse_str_array_with_default(v, "processes", &[]))
                .unwrap_or_default(),
            clean_services: cleanup
                .map(|v| parse_str_array_with_default(v, "services", &[]))
                .unwrap_or_default(),
            ngx_model_subdirs: cleanup
                .map(|v| parse_str_array_with_default(v, "ngx_model_subdirs", &[]))
                .unwrap_or_default(),
            dangling_root_devices: cleanup
                .map(|v| parse_str_array_with_default(v, "dangling_root_devices", &[]))
                .unwrap_or_default(),
            inf_markers_display: cleanup
                .map(|v| parse_str_array_with_default(v, "inf_markers_display", &[]))
                .unwrap_or_default(),
            inf_markers_all: cleanup
                .map(|v| parse_str_array_with_default(v, "inf_markers_all", &[]))
                .unwrap_or_default(),
            inf_bypass_markers: parse_str_array_with_default(&root, "inf_bypass_markers", &[]),
            component_sizes_mb: ComponentSizesMb::default(),
            mutant_hwids: Vec::new(),
        };
        let physx_upgrade_codes = parse_str_array_with_default(&root, "physx_default_upgrade_codes", &[]);
        EmbeddedProfileDefaults {
            meta,
            physx_upgrade_codes,
        }
    })
}

pub(crate) fn default_inf_markers(display_only: bool) -> &'static [String] {
    let meta = &embedded_profile_defaults().meta;
    if display_only {
        &meta.inf_markers_display
    } else {
        &meta.inf_markers_all
    }
}

pub(crate) fn default_physx_upgrade_codes() -> &'static [String] {
    &embedded_profile_defaults().physx_upgrade_codes
}

impl Default for PackageMeta {
    fn default() -> Self {
        embedded_profile_defaults().meta.clone()
    }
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
        estimated_mb: v.get("estimated_mb").and_then(|n| n.as_i64()).unwrap_or(def.estimated_mb as i64).max(1) as u64,
        vcpp_version: parse_non_empty_str(&v, "vcpp_version", &def.vcpp_version),
        vcpp_min_build: v.get("vcpp_min_build").and_then(|n| n.as_i64()).unwrap_or(def.vcpp_min_build as i64).max(1) as u32,
        vcpp_x64_exe: parse_non_empty_str(&v, "vcpp_x64_exe", &def.vcpp_x64_exe),
        vcpp_x86_exe: parse_non_empty_str(&v, "vcpp_x86_exe", &def.vcpp_x86_exe),
        display_inf: parse_non_empty_str(&v, "display_inf", &def.display_inf),
        catalog_file: parse_non_empty_str(&v, "catalog_file", &def.catalog_file),
        eac_whql_catalog_file: parse_non_empty_str(&v, "eac_whql_catalog_file", &def.eac_whql_catalog_file),
        eac_display_catalog_file: parse_non_empty_str(&v, "eac_display_catalog_file", &def.eac_display_catalog_file),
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
        inf_bypass_markers: parse_str_array_with_default(&v, "inf_bypass_markers", &def.inf_bypass_markers),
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

/// Parse `Showcase/package_meta.json` (or sibling `package_meta.json`) through `SystemOps`.
/// Fails explicitly if missing or malformed so installs never silently drop `mutant_hwids` or version metadata.
pub fn try_load_package_meta_with_ops(ops: &dyn SystemOps, pkg_root: &Path) -> Result<PackageMeta, String> {
    let showcase_p = pkg_root.join("Showcase").join("package_meta.json");
    let local_p = pkg_root.join("package_meta.json");
    let p = if ops.path_is_file(&showcase_p) {
        showcase_p
    } else if ops.path_is_file(&local_p) {
        local_p
    } else {
        return Err(format!("package_meta.json not found under {}", pkg_root.display()));
    };

    let txt = ops
        .read_to_string(&p)
        .map_err(|e| format!("Failed to read {}: {e}", p.display()))?;
    parse_package_meta_json_str(&txt, &p.display().to_string())
}

pub fn try_load_package_meta(pkg_root: &Path) -> Result<PackageMeta, String> {
    try_load_package_meta_with_ops(&LiveWin32Ops, pkg_root)
}

/// Best-effort loader over ordered candidate paths, logging a warning before falling back to compiled defaults.
#[cfg(test)]
pub fn load_package_meta_candidates_with_ops(ops: &dyn SystemOps, candidates: &[PathBuf]) -> PackageMeta {
    let Some(chosen) = candidates.iter().find(|p| ops.path_is_file(p)) else {
        return PackageMeta::default();
    };
    match ops
        .read_to_string(chosen)
        .and_then(|txt| parse_package_meta_json_str(&txt, &chosen.display().to_string()))
    {
        Ok(m) => m,
        Err(e) => {
            ops.log_line(&format!("WARNING: {e}; using compiled PackageMeta defaults."));
            PackageMeta::default()
        }
    }
}

/// Best-effort loader used by uninstall/legacy paths (logs a warning before falling back to defaults).
pub fn load_package_meta(pkg_root: &Path) -> PackageMeta {
    match try_load_package_meta(pkg_root) {
        Ok(m) => m,
        Err(e) => {
            crate::win32::log_line(&format!("WARNING: {e}; using compiled PackageMeta defaults."));
            PackageMeta::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_embedded_build_profile_json() {
        let def = PackageMeta::default();
        assert!(!def.clean_processes.is_empty());
        assert!(def.clean_services.iter().any(|s| s == "NVDisplay.ContainerLocalSystem"));
        assert!(def.inf_markers_all.iter().any(|m| m == "nvcpl"));
        assert!(!def.inf_bypass_markers.is_empty());
        assert!(!default_physx_upgrade_codes().is_empty());
        assert!(!def.nvpi_files.is_empty());

        let compact = parse_package_meta_json_str(
            r#"{"driver_version":"625.10","estimated_mb":12}"#,
            "compact.json",
        )
        .unwrap();
        assert_eq!(compact.estimated_mb, 12);
    }

    #[test]
    fn parses_all_package_meta_fields_without_default_fallback() {
        let full_json = r#"{
            "driver_version": "630.99",
            "physx_version": "9.28.1111",
            "hdaudio_version": "1.4.2.9",
            "nvpi_version": "3.1.0.0",
            "estimated_mb": 777,
            "vcpp_version": "14.44.35000",
            "vcpp_min_build": 35000,
            "vcpp_x64_exe": "custom_x64.exe",
            "vcpp_x86_exe": "custom_x86.exe",
            "display_inf": "nv_custom.inf",
            "catalog_file": "nv_custom.cat",
            "eac_whql_catalog_file": "nv_disp_whql_orig.cat",
            "eac_display_catalog_file": "nv_disp_eac.cat",
            "nvcpl_files": ["nvcplui.exe", "nvcpl.dll"],
            "nvcpl_required_files": ["nvcplui.exe"],
            "nvcpl_store_pfn": "TestStorePfn_123",
            "nvcpl_reg_startup_flags": ["CustomFlag"],
            "hdaudio_infs": ["nvhda_custom.inf"],
            "ppc_infs": ["nvppc_custom.inf"],
            "official_arp_prefix": "CustomArp.",
            "official_arp_conflict_suffixes": ["Conf1"],
            "nvpi_files": ["nvidiaProfileInspector.exe", "custom.xml"],
            "disable_load_services": ["CustomDisableSvc"],
            "display_verify_files": ["custom_drv.dll"],
            "ppc_device_ids": ["USB\\VID_10DE&PID_1234"],
            "clean_processes": ["custom_proc.exe"],
            "clean_services": ["CustomSvc"],
            "ngx_model_subdirs": ["custom_ngx"],
            "dangling_root_devices": ["ROOT\\CUSTOM"],
            "inf_markers_display": ["custom_disp"],
            "inf_markers_all": ["custom_all"],
            "inf_bypass_markers": ["RM9999999"],
            "component_sizes_mb": {"physx": 11, "hdaudio": 22, "nvcpl": 33, "vcpp": 44, "nvpi": 5},
            "mutant_hwids": ["PCI\\VEN_10DE&DEV_BEEF"]
        }"#;
        let m = parse_package_meta_json_str(full_json, "full.json").unwrap();
        assert_eq!(m.driver_version, "630.99");
        assert_eq!(m.physx_version, "9.28.1111");
        assert_eq!(m.hdaudio_version, "1.4.2.9");
        assert_eq!(m.nvpi_version, "3.1.0.0");
        assert_eq!(m.estimated_mb, 777);
        assert_eq!(m.vcpp_version, "14.44.35000");
        assert_eq!(m.vcpp_min_build, 35000);
        assert_eq!(m.vcpp_x64_exe, "custom_x64.exe");
        assert_eq!(m.vcpp_x86_exe, "custom_x86.exe");
        assert_eq!(m.display_inf, "nv_custom.inf");
        assert_eq!(m.catalog_file, "nv_custom.cat");
        assert_eq!(m.eac_whql_catalog_file, "nv_disp_whql_orig.cat");
        assert_eq!(m.eac_display_catalog_file, "nv_disp_eac.cat");
        assert_eq!(m.nvcpl_files, vec!["nvcplui.exe", "nvcpl.dll"]);
        assert_eq!(m.nvcpl_required_files, vec!["nvcplui.exe"]);
        assert_eq!(m.nvcpl_store_pfn, "TestStorePfn_123");
        assert_eq!(m.nvcpl_reg_startup_flags, vec!["CustomFlag"]);
        assert_eq!(m.hdaudio_infs, vec!["nvhda_custom.inf"]);
        assert_eq!(m.ppc_infs, vec!["nvppc_custom.inf"]);
        assert_eq!(m.official_arp_prefix, "CustomArp.");
        assert_eq!(m.official_arp_conflict_suffixes, vec!["Conf1"]);
        assert_eq!(m.nvpi_files, vec!["nvidiaProfileInspector.exe", "custom.xml"]);
        assert_eq!(m.disable_load_services, vec!["CustomDisableSvc"]);
        assert_eq!(m.display_verify_files, vec!["custom_drv.dll"]);
        assert_eq!(m.ppc_device_ids, vec![r"USB\VID_10DE&PID_1234"]);
        assert_eq!(m.clean_processes, vec!["custom_proc.exe"]);
        assert_eq!(m.clean_services, vec!["CustomSvc"]);
        assert_eq!(m.ngx_model_subdirs, vec!["custom_ngx"]);
        assert_eq!(m.dangling_root_devices, vec![r"ROOT\CUSTOM"]);
        assert_eq!(m.inf_markers_display, vec!["custom_disp"]);
        assert_eq!(m.inf_markers_all, vec!["custom_all"]);
        assert_eq!(m.inf_bypass_markers, vec!["RM9999999"]);
        assert_eq!(
            m.component_sizes_mb,
            ComponentSizesMb { physx: 11, hdaudio: 22, nvcpl: 33, vcpp: 44, nvpi: 5 }
        );
        assert_eq!(m.mutant_hwids, vec![r"PCI\VEN_10DE&DEV_BEEF"]);

        let legacy_ppc = parse_package_meta_json_str(
            r#"{"driver_version":"630.99","ppc_inf":"nvppc_legacy.inf"}"#,
            "legacy_ppc.json",
        )
        .unwrap();
        assert_eq!(legacy_ppc.ppc_infs, vec!["nvppc_legacy.inf"]);
    }
}
