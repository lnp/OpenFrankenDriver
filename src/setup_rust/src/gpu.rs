//! GPU detection, INF selection, VC++ Runtime checks, and package metadata loading.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::json_mini;
use crate::win32::{self, RegView};

#[derive(Debug, Clone)]
pub struct PackageMeta {
    pub driver_version: String,
    pub physx_version: String,
    pub hdaudio_version: String,
    pub nvpi_version: String,
    pub estimated_mb: u64,
}

impl Default for PackageMeta {
    fn default() -> Self {
        Self {
            driver_version: "621.40".to_string(),
            physx_version: "9.26.0904".to_string(),
            hdaudio_version: "1.4.6.6".to_string(),
            nvpi_version: "3.0.2.1".to_string(),
            estimated_mb: 3200,
        }
    }
}

pub fn load_package_meta(pkg_root: &Path) -> PackageMeta {
    let p = pkg_root.join("Showcase").join("package_meta.json");
    if let Ok(txt) = fs::read_to_string(p) {
        if let Ok(v) = json_mini::parse(&txt) {
            return PackageMeta {
                driver_version: v.get_str("driver_version").unwrap_or("621.40").to_string(),
                physx_version: v.get_str("physx_version").unwrap_or("9.26.0904").to_string(),
                hdaudio_version: v.get_str("hdaudio_version").unwrap_or("1.4.6.6").to_string(),
                nvpi_version: v.get_str("nvpi_version").unwrap_or("3.0.2.1").to_string(),
                estimated_mb: v.get("estimated_mb").and_then(|n| n.as_i64()).unwrap_or(3200).max(500) as u64,
            };
        }
    }
    PackageMeta::default()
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

pub fn detect_system_summary() -> SystemSummary {
    let devs = win32::enum_pci_nvidia_devices(true);
    let mut gpu_names = Vec::new();
    let mut hwids = Vec::new();
    let mut has_ppc_hw = false;
    let mut current_ver: Option<String> = None;

    for dev in devs {
        for h in &dev.hwids {
            let up = h.to_ascii_uppercase();
            if up.contains("DEV_1AD7") || up.contains("DEV_1AD9") || up.contains("DEV_1ADB") || up.contains("DEV_1AED") {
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
            if let Some(raw) = win32::reg_read_string(&class_reg, "DriverVersion", RegView::Native64) {
                current_ver = Some(format_nvidia_version(&raw));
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
        vc_x64_ok: is_vcpp_installed(r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X64", RegView::Native64),
        vc_x86_ok: is_vcpp_installed(r"HKLM\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\X86", RegView::Wow32),
    }
}

/// Convert Windows DriverVersion (`32.0.16.2140`) to NVIDIA display version (`621.40`).
pub fn format_nvidia_version(raw: &str) -> String {
    let parts: Vec<&str> = raw.trim().split('.').collect();
    if parts.len() == 4 {
        let p3 = parts[2];
        let p4 = parts[3];
        if !p3.is_empty() && p4.len() == 4 {
            let last_two = p4.chars().last().unwrap_or('0');
            let _ = last_two;
            let digits = format!("{}{}", p3.chars().last().unwrap_or('0'), p4);
            if digits.len() == 5 {
                return format!("{}.{}", &digits[..3], &digits[3..]);
            }
        }
    }
    raw.to_string()
}

fn is_vcpp_installed(key: &str, view: RegView) -> bool {
    if win32::reg_read_dword(key, "Installed", view) != Some(1) {
        return false;
    }
    // MSVCRuntime_2019.nvi ships 14.42.34438.0
    win32::reg_read_dword(key, "Bld", view).unwrap_or(0) >= 34438
}

/// Choose Display.Driver INF file for detected GPU HWIDs:
/// Checks universal `nv_dispi.inf` first (~0.7 MiB, instant); falls back to OEM INFs only if needed.
pub fn select_display_inf(display_dir: &Path, hwids: &[String]) -> PathBuf {
    let primary = display_dir.join("nv_dispi.inf");
    if hwids.is_empty() || !primary.is_file() {
        return primary;
    }

    if inf_contains_any_hwid(&primary, hwids) {
        return primary;
    }

    if let Ok(entries) = fs::read_dir(display_dir) {
        let mut oems: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|x| x.path()))
            .filter(|p| {
                p.extension().and_then(|e| e.to_str()).map(|s| s.eq_ignore_ascii_case("inf")).unwrap_or(false)
                    && !p.file_name().and_then(|n| n.to_str()).map(|s| s.eq_ignore_ascii_case("nv_dispi.inf")).unwrap_or(false)
            })
            .collect();
        oems.sort();
        for oem in oems {
            if inf_uses_nv_disp_catalog(&oem) && inf_contains_any_hwid(&oem, hwids) {
                win32::log_line(&format!("Matched OEM INF instead of nv_dispi.inf: {}", oem.display()));
                return oem;
            }
        }
    }
    primary
}

fn inf_uses_nv_disp_catalog(inf_path: &Path) -> bool {
    let Ok(bytes) = fs::read(inf_path) else {
        return false;
    };
    let slice = &bytes[..bytes.len().min(64 * 1024)];
    let txt = decode_inf_text(slice).to_ascii_lowercase();
    for line in txt.lines() {
        let clean = line.split(';').next().unwrap_or("").trim();
        if let Some((k, v)) = clean.split_once('=') {
            if k.trim().starts_with("catalogfile") {
                return v.trim() == "nv_disp.cat";
            }
        }
    }
    false
}

fn decode_inf_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    // Heuristic: UTF-16LE without BOM has frequent 0x00 in odd byte positions
    if bytes.len() >= 8 && bytes[1] == 0 && bytes[3] == 0 {
        let u16s: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn inf_contains_any_hwid(inf_path: &Path, hwids: &[String]) -> bool {
    let Ok(bytes) = fs::read(inf_path) else {
        return false;
    };
    let text = decode_inf_text(&bytes).to_ascii_uppercase();
    // Match most-specific HWID first, checking both full string and stripped &REV_XX suffix.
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
        return false;
    }
    for raw_line in text.lines() {
        let line = raw_line.split(';').next().unwrap_or("").trim();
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
            let clean_tok = tok.trim();
            if !clean_tok.starts_with("PCI\\VEN_10DE&DEV_") {
                continue;
            }
            if candidates.iter().any(|cand| {
                clean_tok == cand
                    || clean_tok.starts_with(&format!("{cand}&"))
                    || cand.starts_with(&format!("{clean_tok}&"))
            }) {
                return true;
            }
        }
    }
    false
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

/// Find NVIDIA Display / HDAudio / PPC OEM INFs directly in `C:\Windows\INF` without matching unrelated drivers.
pub fn find_nvidia_oem_infs(windows_inf_dir: &Path) -> Vec<String> {
    find_matching_oem_infs(windows_inf_dir, false)
}

/// Find ONLY NVIDIA Display OEM INFs (`Display` class + NVIDIA binary/HWID/provider), leaving Audio/PPC intact.
pub fn find_nvidia_display_oem_infs(windows_inf_dir: &Path) -> Vec<String> {
    find_matching_oem_infs(windows_inf_dir, true)
}

fn find_matching_oem_infs(windows_inf_dir: &Path, display_only: bool) -> Vec<String> {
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
            if is_nvidia_inf(&p, display_only) {
                matched.push(low);
            }
        }
    }
    matched.sort();
    matched
}

fn is_nvidia_inf(inf_path: &Path, display_only: bool) -> bool {
    let Ok(bytes) = fs::read(inf_path) else {
        return false;
    };
    let slice = &bytes[..bytes.len().min(96 * 1024)];
    let txt = decode_inf_text(slice).to_ascii_lowercase();

    let is_display_class = txt.contains("{4d36e968-e325-11ce-bfc1-08002be10318}")
        || txt.contains("class       = display")
        || txt.contains("class=display")
        || txt.contains("class = display");
    let is_media_or_usb = txt.contains("{4d36e96c-e325-11ce-bfc1-08002be10318}")
        || txt.contains("{36fc9e60-c465-11cf-8056-444553540000}");

    if display_only {
        if !is_display_class {
            return false;
        }
        return txt.contains("pci\\ven_10de")
            || txt.contains("nvlddmkm.sys")
            || txt.contains("nv_disp.cat");
    }

    if !(is_display_class || is_media_or_usb) {
        return false;
    }
    txt.contains("pci\\ven_10de")
        || txt.contains("hdaudio\\func_01&ven_10de")
        || txt.contains("nvlddmkm.sys")
        || txt.contains("nvhda64v.sys")
        || txt.contains("nvvad64v.sys")
        || txt.contains("ucmcxucsinvppc.sys")
        || txt.contains("nv_disp.cat")
        || txt.contains("nvhda.cat")
        || txt.contains("nvvad.cat")
        || txt.contains("nvppc.cat")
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
        assert!(!inf_uses_nv_disp_catalog(&commented));

        let valid_model = dir.join("valid_model.inf");
        fs::write(
            &valid_model,
            "[Version]\r\nCatalogFile = NV_DISP.CAT\r\n[NVIDIA_Devices]\r\n%DEV% = Section001, PCI\\VEN_10DE&DEV_2204&SUBSYS_123410DE\r\n",
        ).unwrap();
        assert!(inf_uses_nv_disp_catalog(&valid_model));
        assert!(inf_contains_any_hwid(&valid_model, &["PCI\\VEN_10DE&DEV_2204&REV_A1".to_string()]));
        assert!(inf_contains_any_hwid(
            &real_disp,
            &["PCI\\VEN_10DE&DEV_249D&SUBSYS_123410DE&REV_A1".to_string()]
        ));
        assert!(!inf_contains_any_hwid(
            &valid_model,
            &["PCI\\VEN_10DE&DEV_2204&SUBSYS_999910DE".to_string()]
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}
