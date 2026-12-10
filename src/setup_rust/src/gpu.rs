//! GPU detection, INF selection, and VC++ Runtime checks.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[allow(unused_imports)]
pub use crate::package_meta::{
    load_package_meta, parse_package_meta_json_str, try_load_package_meta, ComponentSizesMb, PackageMeta,
};
use crate::package_meta::default_inf_markers;
#[cfg(test)]
use crate::sys_ops::LiveWin32Ops;
use crate::sys_ops::SystemOps;
use crate::win32::RegView;

#[derive(Debug, Clone, Default)]
pub struct SystemSummary {
    pub gpu_names: Vec<String>,
    pub hwids: Vec<String>,
    pub has_ppc_hw: bool,
    pub current_driver_version: Option<String>,
    pub openfranken_installed_version: Option<String>,
    pub foreign_nvidia_detected: bool,
    pub vc_x64_ok: bool,
    pub vc_x86_ok: bool,
}

impl SystemSummary {
    /// True when a third-party NVIDIA display driver or official NVIDIA App/NVI2 installation is present without OpenFrankenDriver.
    pub fn has_foreign_nvidia(&self) -> bool {
        self.foreign_nvidia_detected
            || (self.current_driver_version.is_some() && self.openfranken_installed_version.is_none())
    }
}

#[cfg(test)]
pub fn detect_system_summary(meta: &PackageMeta) -> SystemSummary {
    detect_system_summary_with_ops(&LiveWin32Ops, meta)
}

pub fn detect_system_summary_with_ops(ops: &dyn SystemOps, meta: &PackageMeta) -> SystemSummary {
    let devs = ops.enum_pci_nvidia_devices(true);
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
            let is_nv_provider = ops
                .reg_read_string(&class_reg, "ProviderName", RegView::Native64)
                .map(|p| p.to_ascii_uppercase().contains("NVIDIA"))
                .unwrap_or(false);
            if is_nv_provider {
                if let Some(raw) = ops.reg_read_string(&class_reg, "DriverVersion", RegView::Native64) {
                    current_ver = Some(format_nvidia_version(&raw));
                }
            }
        }
    }

    let of_ver = ops.reg_read_string(
        ofd_core::constants::ARP_KEY_PATH,
        "DisplayVersion",
        RegView::Native64,
    );

    let arp_pref_up = meta.official_arp_prefix.to_ascii_uppercase();
    let arp_subkeys = if !arp_pref_up.is_empty() {
        ops.reg_enum_subkeys(r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall", RegView::Native64)
    } else {
        Vec::new()
    };
    let has_official_conflict_arp = arp_subkeys.iter().any(|k| {
        let up = k.to_ascii_uppercase();
        if !up.starts_with(&arp_pref_up) {
            return false;
        }
        let suffix = &k[arp_pref_up.len()..];
        !crate::installer::cleanup::is_preserved_sdk_arp_suffix(suffix)
            && meta
                .official_arp_conflict_suffixes
                .iter()
                .any(|s| suffix.eq_ignore_ascii_case(s))
    });

    let foreign_nvidia_detected = if of_ver.is_some() {
        has_official_conflict_arp
    } else if current_ver.is_some() {
        true
    } else {
        let has_official_arp = arp_subkeys.iter().any(|k| {
            let up = k.to_ascii_uppercase();
            up.starts_with(&arp_pref_up)
                && !crate::installer::cleanup::is_preserved_sdk_arp_suffix(&k[arp_pref_up.len()..])
        });
        let pf64_nv = ops.program_files_64().join("NVIDIA Corporation");
        let pfx86_nv = ops.program_files_x86().join("NVIDIA Corporation");
        let has_official_dirs = ["Installer2", "NVIDIA App", "NVIDIA GeForce Experience"]
            .iter()
            .any(|sub| ops.path_is_dir(&pf64_nv.join(sub)))
            || ["NVIDIA App", "NVIDIA GeForce Experience"]
                .iter()
                .any(|sub| ops.path_is_dir(&pfx86_nv.join(sub)));
        let has_display_oems = !ops
            .find_nvidia_display_oem_infs(&ops.windows_inf_dir(), &meta.inf_markers_display)
            .is_empty();
        has_official_arp || has_official_dirs || has_display_oems
    };

    SystemSummary {
        gpu_names,
        hwids,
        has_ppc_hw,
        current_driver_version: current_ver,
        openfranken_installed_version: of_ver,
        foreign_nvidia_detected,
        vc_x64_ok: is_vcpp_installed(ops, r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X64", RegView::Native64, meta.vcpp_min_build),
        vc_x86_ok: is_vcpp_installed(ops, r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X86", RegView::Wow32, meta.vcpp_min_build),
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

/// Compare two numeric NVIDIA driver version strings (e.g. `"621.47"` vs `"566.36"`).
pub(crate) fn compare_nvidia_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let parse = |s: &str| -> Option<Vec<u32>> {
        let nums: Vec<u32> = s
            .trim()
            .split('.')
            .filter(|p| !p.is_empty())
            .map(|p| p.parse::<u32>().ok())
            .collect::<Option<Vec<u32>>>()?;
        if nums.is_empty() { None } else { Some(nums) }
    };
    let mut va = parse(a)?;
    let mut vb = parse(b)?;
    let len = va.len().max(vb.len());
    va.resize(len, 0);
    vb.resize(len, 0);
    Some(va.cmp(&vb))
}

fn is_vcpp_installed(ops: &dyn SystemOps, key: &str, view: RegView, min_build: u32) -> bool {
    if ops.reg_read_dword(key, "Installed", view) != Some(1) {
        return false;
    }
    ops.reg_read_dword(key, "Bld", view).unwrap_or(0) >= min_build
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

#[cfg(test)]
pub fn select_display_inf_with_contracts(
    display_dir: &Path,
    hwids: &[String],
    mutant_hwids: &[String],
    primary_inf: &str,
    catalog_file: &str,
) -> PathBuf {
    select_display_inf_with_ops(&LiveWin32Ops, display_dir, hwids, mutant_hwids, primary_inf, catalog_file, &[])
}

pub fn select_display_inf_with_ops(
    ops: &dyn SystemOps,
    display_dir: &Path,
    hwids: &[String],
    mutant_hwids: &[String],
    primary_inf: &str,
    catalog_file: &str,
    bypass_markers: &[String],
) -> PathBuf {
    let primary_name = if primary_inf.trim().is_empty() { "nv_dispi.inf" } else { primary_inf.trim() };
    let catalog_name = if catalog_file.trim().is_empty() { "nv_disp.cat" } else { catalog_file.trim() };
    let primary = display_dir.join(primary_name);
    if hwids.is_empty() || !ops.path_is_file(&primary) {
        return primary;
    }

    let is_mutant = hwids_match_mutant_list(hwids, mutant_hwids);
    let primary_score = inf_hwid_match_score(ops, &primary, hwids);
    if is_mutant && primary_score > 0 {
        ops.log_line(&format!("Detected mutant GPU HWID -> enforcing patched {primary_name} (active Error 43 bypass)."));
        return primary;
    }
    if primary_score >= 3 {
        return primary;
    }

    let mut best_oem: Option<(u8, PathBuf)> = None;
    let mut oems: Vec<PathBuf> = ops
        .list_dir_paths(display_dir)
        .into_iter()
        .filter(|p| {
            p.extension().and_then(|e| e.to_str()).map(|s| s.eq_ignore_ascii_case("inf")).unwrap_or(false)
                && !p.file_name().and_then(|n| n.to_str()).map(|s| s.eq_ignore_ascii_case(primary_name)).unwrap_or(false)
        })
        .collect();
    oems.sort();
    for oem in oems {
        let Ok(bytes) = ops.read_bytes(&oem) else {
            continue;
        };
        let text = decode_inf_text(&bytes);
        if !inf_text_uses_catalog(&text, catalog_name) {
            continue;
        }
        if is_mutant && !inf_text_has_active_bypass(&text, bypass_markers) {
            continue;
        }
        let sc = inf_text_hwid_match_score(&text, hwids);
        if sc > primary_score {
            if best_oem.as_ref().map(|(bsc, _)| sc > *bsc).unwrap_or(true) {
                best_oem = Some((sc, oem));
                if sc >= 3 {
                    break;
                }
            }
        }
    }
    if let Some((_, oem)) = best_oem {
        ops.log_line(&format!("Matched OEM INF instead of {primary_name}: {}", oem.display()));
        return oem;
    }
    primary
}

fn inf_text_uses_catalog(text: &str, catalog_name: &str) -> bool {
    let expected = catalog_name.to_ascii_lowercase();
    for line in text.lines() {
        let clean = ofd_core::text::strip_inf_comment(line);
        if let Some((k, v)) = clean.split_once('=') {
            if k.trim().eq_ignore_ascii_case("catalogfile") || k.trim().to_ascii_lowercase().starts_with("catalogfile.") {
                if v.trim().trim_matches('"').eq_ignore_ascii_case(&expected) {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
fn inf_uses_catalog(inf_path: &Path, catalog_name: &str) -> bool {
    LiveWin32Ops
        .read_bytes(inf_path)
        .map(|b| inf_text_uses_catalog(&decode_inf_text(&b), catalog_name))
        .unwrap_or(false)
}

pub fn decode_inf_text(bytes: &[u8]) -> String {
    ofd_core::text::decode_utf16le_or_utf8(bytes)
}

fn is_inf_dword_one(raw: &str) -> bool {
    let t = raw.trim();
    if t == "1" {
        return true;
    }
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        return !hex.is_empty() && u32::from_str_radix(hex, 16) == Ok(1);
    }
    false
}

fn inf_text_has_active_bypass(text: &str, markers: &[String]) -> bool {
    let effective: Vec<&str> = if markers.is_empty() {
        vec!["RM1457588"]
    } else {
        let trimmed: Vec<&str> = markers.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
        if trimmed.is_empty() {
            vec!["RM1457588"]
        } else {
            trimmed
        }
    };
    text.lines().any(|line| {
        let clean = ofd_core::text::strip_inf_comment(line);
        let cols: Vec<&str> = clean.split(',').map(|s| s.trim()).collect();
        cols.len() >= 5
            && effective.iter().any(|m| cols[2].eq_ignore_ascii_case(m))
            && is_inf_dword_one(cols[4])
    })
}

pub fn inf_bytes_have_active_bypass(bytes: &[u8], markers: &[String]) -> bool {
    inf_text_has_active_bypass(&decode_inf_text(bytes), markers)
}

/// Returns match specificity score:
/// `3` = exact 4-part `VEN+DEV+SUBSYS` match, `2` = exact 2-part match, `1` = 2-part INF prefix for 4-part HWID, `0` = no match.
fn inf_hwid_match_score(ops: &dyn SystemOps, inf_path: &Path, hwids: &[String]) -> u8 {
    let Ok(bytes) = ops.read_bytes(inf_path) else {
        return 0;
    };
    inf_text_hwid_match_score(&decode_inf_text(&bytes), hwids)
}

fn inf_text_hwid_match_score(inf_text: &str, hwids: &[String]) -> u8 {
    let text = inf_text.to_ascii_uppercase();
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
    inf_hwid_match_score(&LiveWin32Ops, inf_path, hwids) > 0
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

pub(crate) fn is_nvidia_inf_bytes(bytes: &[u8], display_only: bool, markers: &[String]) -> bool {
    let custom_markers: Vec<String> = markers
        .iter()
        .map(|m| m.trim().to_ascii_lowercase())
        .filter(|m| !m.is_empty())
        .collect();
    let fallback = default_inf_markers(display_only);
    let matches_strict_marker = |line: &str| -> bool {
        if !custom_markers.is_empty() {
            custom_markers.iter().any(|m| line.contains(m.as_str()))
        } else {
            fallback.iter().any(|m| line.contains(m.as_str()))
        }
    };

    // Fast [Version] header pre-check over first ~16 KB to reject large unrelated oem*.inf files without full decode.
    let head_len = (bytes.len().min(16 * 1024)) & !1;
    let head_bytes = if head_len > 0 { &bytes[..head_len] } else { bytes };
    let head_low = decode_inf_text(head_bytes).to_ascii_lowercase();
    let mut saw_version_sec = false;
    let mut in_version_sec = false;
    let mut head_class_known = false;
    let mut head_class_allowed = false;
    let mut head_has_marker_or_nv = false;
    for raw_line in head_low.lines() {
        let trim = ofd_core::text::strip_inf_comment(raw_line).trim();
        if trim.is_empty() {
            continue;
        }
        if !head_has_marker_or_nv && matches_strict_marker(trim) {
            head_has_marker_or_nv = true;
        }
        if trim.starts_with('[') && trim.ends_with(']') {
            let sec = trim[1..trim.len() - 1].trim();
            if sec == "version" {
                saw_version_sec = true;
                in_version_sec = true;
            } else if in_version_sec {
                break;
            }
            continue;
        }
        if !in_version_sec {
            continue;
        }
        let Some((k_raw, v_raw)) = trim.split_once('=') else {
            continue;
        };
        let kl = k_raw.trim();
        let vl = v_raw.trim().trim_matches('"').trim();
        if kl == "provider" && vl.contains("nvidia") {
            head_has_marker_or_nv = true;
        } else if kl == "catalogfile" || kl.starts_with("catalogfile.") {
            if vl.starts_with("nv") {
                head_has_marker_or_nv = true;
            }
        } else if kl == "classguid" && !vl.is_empty() {
            head_class_known = true;
            if vl == "{4d36e968-e325-11ce-bfc1-08002be10318}"
                || (!display_only
                    && matches!(
                        vl,
                        "{4d36e96c-e325-11ce-bfc1-08002be10318}"
                            | "{36fc9e60-c465-11cf-8056-444553540000}"
                            | "{d48179be-ec20-11d1-b6b8-00c04fa372a7}"
                            | "{4d36e97d-e325-11ce-bfc1-08002be10318}"
                            | "{e2f84ce7-8efa-411c-aa69-97454ca4cb57}"
                            | "{5c4c3332-344d-483c-8739-259e934c9cc8}"
                    ))
            {
                head_class_allowed = true;
            }
        } else if kl == "class" && !vl.is_empty() {
            head_class_known = true;
            if vl == "display"
                || (!display_only
                    && matches!(vl, "extension" | "softwarecomponent" | "media" | "usb" | "ucm" | "system"))
            {
                head_class_allowed = true;
            }
        }
    }
    if saw_version_sec && head_class_known && !head_class_allowed && (display_only || !head_has_marker_or_nv) {
        return false;
    }

    let raw_txt = decode_inf_text(bytes).to_ascii_lowercase();

    let mut is_display_class = false;
    let mut is_aux_nv_class = false;
    let mut has_marker = false;
    let mut in_strings = false;
    let mut strings_map: Vec<(&str, &str)> = Vec::new();
    let mut provider_vals: Vec<&str> = Vec::new();

    for raw_line in raw_txt.lines() {
        let trim = ofd_core::text::strip_inf_comment(raw_line).trim();
        if trim.is_empty() {
            continue;
        }
        if !has_marker {
            has_marker = matches_strict_marker(trim);
        }
        if !is_display_class && trim.contains("{4d36e968-e325-11ce-bfc1-08002be10318}") {
            is_display_class = true;
        } else if !is_aux_nv_class
            && (trim.contains("{4d36e96c-e325-11ce-bfc1-08002be10318}")
                || trim.contains("{36fc9e60-c465-11cf-8056-444553540000}")
                || trim.contains("{d48179be-ec20-11d1-b6b8-00c04fa372a7}")
                || trim.contains("{4d36e97d-e325-11ce-bfc1-08002be10318}")
                || trim.contains("{e2f84ce7-8efa-411c-aa69-97454ca4cb57}")
                || trim.contains("{5c4c3332-344d-483c-8739-259e934c9cc8}"))
        {
            is_aux_nv_class = true;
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

    let resolve_provider_is_nv = |p: &str| -> Option<bool> {
        let pt = p.trim();
        if pt.is_empty() {
            return None;
        }
        if pt.contains("nvidia") {
            return Some(true);
        }
        if pt.starts_with('%') && pt.ends_with('%') && pt.len() >= 3 {
            let token = &pt[1..pt.len() - 1];
            if let Some((_, sv)) = strings_map.iter().find(|&&(sk, _)| sk == token) {
                return Some(sv.contains("nvidia"));
            }
            return None;
        }
        Some(false)
    };
    let mut has_nvidia_provider = false;
    let mut has_non_nvidia_provider = false;
    for &p in &provider_vals {
        match resolve_provider_is_nv(p) {
            Some(true) => has_nvidia_provider = true,
            Some(false) => has_non_nvidia_provider = true,
            None => {}
        }
    }
    if has_non_nvidia_provider && !has_nvidia_provider {
        return false;
    }

    if display_only {
        if !is_display_class {
            return false;
        }
        return has_nvidia_provider || has_marker;
    }

    if is_display_class || is_aux_nv_class {
        return has_nvidia_provider || has_marker;
    }
    has_marker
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

        // Non-NVIDIA Display provider mentioning VEN_10DE must be rejected, and mutants must not fall back to unpatched OEM INFs
        assert!(!is_nvidia_inf_bytes(
            b"[Version]\nClass = Display\nProvider = \"Contoso\"\n[Models]\nPCI\\VEN_10DE\n",
            true,
            &[],
        ));
        let sel_dir = dir.join("sel_mutant");
        fs::create_dir_all(&sel_dir).unwrap();
        fs::write(
            sel_dir.join("nv_dispi.inf"),
            "[Version]\r\nCatalogFile = nv_disp.cat\r\n[Models]\r\n%M% = SecA, PCI\\VEN_10DE&DEV_249D\r\n[SecA.AddReg]\r\nHKR,,RM1457588,0x00010001,1\r\n",
        ).unwrap();
        fs::write(
            sel_dir.join("nv_unpatched.inf"),
            "[Version]\r\nCatalogFile = nv_disp.cat\r\n[Models]\r\n%M% = SecB, PCI\\VEN_10DE&DEV_249D&SUBSYS_999910DE\r\n[SecB.AddReg]\r\nHKR,,SomeOther,0x00010001,1\r\n",
        ).unwrap();
        let chosen = select_display_inf_with_contracts(
            &sel_dir,
            &[r"PCI\VEN_10DE&DEV_249D&SUBSYS_999910DE".to_string()],
            &[r"PCI\VEN_10DE&DEV_249D".to_string()],
            "nv_dispi.inf",
            "nv_disp.cat",
        );
        assert_eq!(chosen.file_name().and_then(|n| n.to_str()), Some("nv_dispi.inf"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_system_summary_and_select_display_inf_work_purely_in_virtual_ops() {
        use crate::sys_ops::VirtualOps;

        let ops = VirtualOps::new_empty();
        ops.pci_devices.borrow_mut().push(crate::win32::EnumDevice {
            instance_id: r"PCI\VEN_10DE&DEV_249D&SUBSYS_999910DE\1".to_string(),
            desc: "NVIDIA Virtual Mutant".to_string(),
            class_name: "Display".to_string(),
            is_display_class_guid: true,
            is_display_gpu: true,
            hwids: vec![r"PCI\VEN_10DE&DEV_249D&SUBSYS_999910DE".to_string()],
            driver_key: r"{4d36e968-e325-11ce-bfc1-08002be10318}\0000".to_string(),
            dev_inst: 1,
        });
        ops.reg_set_string(
            r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0000",
            "ProviderName",
            "NVIDIA",
            RegView::Native64,
        ).unwrap();
        ops.reg_set_string(
            r"HKLM\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}\0000",
            "DriverVersion",
            "32.0.16.2510",
            RegView::Native64,
        ).unwrap();
        ops.reg_set_dword(r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X64", "Installed", 1, RegView::Native64).unwrap();
        ops.reg_set_dword(r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X64", "Bld", 35000, RegView::Native64).unwrap();

        let mut meta = PackageMeta::default();
        meta.vcpp_min_build = 34438;
        meta.mutant_hwids = vec![r"PCI\VEN_10DE&DEV_249D".to_string()];
        meta.inf_bypass_markers = vec!["RM9999999".to_string()];
        meta.official_arp_prefix = "{B2FE1952-0186-46C3-BAEC-A80AA35AC5B8}_".to_string();
        meta.official_arp_conflict_suffixes = vec!["Display.Driver".to_string()];

        let sum = detect_system_summary_with_ops(&ops, &meta);
        assert_eq!(sum.gpu_names, vec!["NVIDIA Virtual Mutant".to_string()]);
        assert_eq!(sum.current_driver_version.as_deref(), Some("625.10"));
        assert!(sum.has_foreign_nvidia(), "3rd-party NVIDIA driver without OpenFranken ARP must set foreign_nvidia_detected");
        assert!(sum.vc_x64_ok);
        assert!(!sum.vc_x86_ok);

        // Once OpenFrankenDriver ARP is present, same system is no longer treated as foreign
        ops.reg_set_string(ofd_core::constants::ARP_KEY_PATH, "DisplayVersion", "621.40", RegView::Native64).unwrap();
        let sum_ofd = detect_system_summary_with_ops(&ops, &meta);
        assert!(!sum_ofd.has_foreign_nvidia());

        // CUDA/Nsight SDK ARP keys must not trigger foreign_nvidia_detected over OFD ARP
        ops.reg_ensure_key(
            &format!(r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{}CUDA_Runtime", meta.official_arp_prefix),
            RegView::Native64,
        ).unwrap();
        assert!(!detect_system_summary_with_ops(&ops, &meta).has_foreign_nvidia());

        // If an official conflict driver ARP (Display.Driver) reappears on top of OFD, flag foreign_nvidia_detected again
        ops.reg_ensure_key(
            &format!(r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{}Display.Driver", meta.official_arp_prefix),
            RegView::Native64,
        ).unwrap();
        assert!(detect_system_summary_with_ops(&ops, &meta).has_foreign_nvidia());

        // Even with no active display GPU driver, leftover NVIDIA App directory triggers foreign_nvidia_detected
        let ops_leftover = VirtualOps::new_empty();
        ops_leftover.seed_dir(&ops_leftover.program_files_64().join("NVIDIA Corporation").join("NVIDIA App"));
        let sum_leftover = detect_system_summary_with_ops(&ops_leftover, &meta);
        assert!(sum_leftover.has_foreign_nvidia());

        let drv_dir = Path::new(r"C:\VirtPkg\Display.Driver");
        ops.seed_file(
            &drv_dir.join("nv_dispi.inf"),
            b"[Version]\r\nCatalogFile = nv_disp.cat\r\n[Models]\r\n%M% = SecA, PCI\\VEN_10DE&DEV_0001\r\n",
        );
        ops.seed_file(
            &drv_dir.join("nv_oem_unpatched.inf"),
            b"[Version]\r\nCatalogFile = nv_disp.cat\r\n[Models]\r\n%M% = SecB, PCI\\VEN_10DE&DEV_249D&SUBSYS_999910DE\r\n",
        );
        ops.seed_file(
            &drv_dir.join("nv_oem.inf"),
            b"[Version]\r\nCatalogFile = nv_disp.cat\r\n[Models]\r\n%M% = SecC, PCI\\VEN_10DE&DEV_249D\r\n[SecC.AddReg]\r\nHKR,,RM9999999,0x00010001,1\r\n",
        );
        let picked = ops.select_display_inf(
            drv_dir,
            &sum.hwids,
            &meta.mutant_hwids,
            "nv_dispi.inf",
            "nv_disp.cat",
            &meta.inf_bypass_markers,
        );
        assert_eq!(picked.file_name().and_then(|n| n.to_str()), Some("nv_oem.inf"));

        let markers = vec!["RM1457588".to_string()];
        assert!(inf_bytes_have_active_bypass(b"HKR,,RM1457588,0x00010001,0x01\r\n", &markers));
        assert!(inf_bytes_have_active_bypass(b"HKR,,RM1457588,0x00010001,0X0001\r\n", &markers));
        assert!(!inf_bytes_have_active_bypass(b"HKR,,RM1457588,0x00010001,0x00\r\n", &markers));
        let empty_markers = vec![String::new(), "   ".to_string()];
        assert!(!inf_bytes_have_active_bypass(b"HKR,,OTHER,0x00010001,1\r\n", &empty_markers));
        assert!(inf_bytes_have_active_bypass(b"HKR,,RM1457588,0x00010001,1\r\n", &empty_markers));

        // Large non-Display Net INF mentioning nvlddmkm late in comments must be rejected fast by [Version] prefix guard
        let mut net_inf = b"[Version]\r\nClass=Net\r\nClassGUID={4d36e972-e325-11ce-bfc1-08002be10318}\r\n[Strings]\r\n".to_vec();
        net_inf.extend_from_slice(&vec![b' '; 20_000]);
        net_inf.extend_from_slice(b"\r\n; nvlddmkm.sys\r\n");
        assert!(!is_nvidia_inf_bytes(&net_inf, false, &[]));

        // Future auxiliary INF with a novel ClassGUID is accepted when strict inf_markers_all match (and rejected without markers)
        let novel_aux_ok = b"[Version]\r\nClass=ComputeUnit\r\nClassGUID={aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}\r\nCatalogFile=nv_compute.cat\r\nProvider=%NV%\r\n[SourceDisksFiles]\r\nnvcompute.dll=1\r\n[Strings]\r\nNV=\"NVIDIA\"\r\n";
        let novel_aux_bad_prov = b"[Version]\r\nClass=ComputeUnit\r\nClassGUID={aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}\r\nCatalogFile=nv_compute.cat\r\nProvider=\"Acme Corp\"\r\n";
        let custom_markers = vec!["nv_compute.cat".to_string()];
        assert!(is_nvidia_inf_bytes(novel_aux_ok, false, &custom_markers));
        assert!(!is_nvidia_inf_bytes(novel_aux_ok, true, &custom_markers));
        assert!(!is_nvidia_inf_bytes(novel_aux_bad_prov, false, &custom_markers));
    }
}
