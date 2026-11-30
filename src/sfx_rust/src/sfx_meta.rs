//! SFX overlay parser: locates bounded `.7z` payload after PE sections and reads `;!@OFD@!1` metadata.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use ofd_core::constants::{OFD_MAGIC_END, OFD_MAGIC_START};
use ofd_core::i18n::tr;

#[derive(Clone)]
pub struct SfxMeta {
    pub version: String,
    pub install_dir: PathBuf,
    pub archive_offset: u64,
    pub archive_len: u64,
}

pub fn expand_system_drive(raw: &str) -> String {
    let sys_drv = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    raw.replace("%SystemDrive%", &sys_drv).replace("%systemdrive%", &sys_drv)
}

pub fn find_pe_end(head: &[u8]) -> Result<usize, String> {
    if head.len() < 0x40 || head[0] != b'M' || head[1] != b'Z' {
        return Err(tr("Некорректный PE-заголовок MZ.", "Invalid PE MZ header.").to_string());
    }
    let e_lfanew = u32::from_le_bytes(head[0x3C..0x40].try_into().unwrap()) as usize;
    if e_lfanew + 24 > head.len() || &head[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return Err(tr("Некорректный PE-заголовок NT.", "Invalid PE NT header.").to_string());
    }
    let num_sections =
        u16::from_le_bytes(head[e_lfanew + 6..e_lfanew + 8].try_into().unwrap()) as usize;
    let opt_size =
        u16::from_le_bytes(head[e_lfanew + 20..e_lfanew + 22].try_into().unwrap()) as usize;
    let sec_table = e_lfanew + 24 + opt_size;
    let sec_end = sec_table + num_sections * 40;
    if sec_end > head.len() {
        return Err(tr("Таблица секций PE выходит за буфер заголовка.", "PE section table exceeds header buffer.").to_string());
    }
    let mut max_raw = sec_end;
    for i in 0..num_sections {
        let off = sec_table + i * 40;
        let raw_size = u32::from_le_bytes(head[off + 16..off + 20].try_into().unwrap()) as usize;
        let raw_ptr = u32::from_le_bytes(head[off + 20..off + 24].try_into().unwrap()) as usize;
        if raw_ptr > 0 {
            max_raw = max_raw.max(raw_ptr.saturating_add(raw_size));
        }
    }
    Ok(max_raw)
}

pub fn parse_version_from_exe_name(exe_path: &Path) -> Option<String> {
    if let Some(stem) = exe_path.file_stem().and_then(|s| s.to_str()) {
        let bytes = stem.as_bytes();
        for w in bytes.windows(6) {
            if w[0].is_ascii_digit()
                && w[1].is_ascii_digit()
                && w[2].is_ascii_digit()
                && w[3] == b'.'
                && w[4].is_ascii_digit()
                && w[5].is_ascii_digit()
            {
                if let Ok(s) = std::str::from_utf8(w) {
                    return Some(s.to_string());
                }
            }
        }
    }
    None
}

pub fn decode_7z_magic() -> [u8; 6] {
    // Obfuscated bytes so our own .rdata doesn't hold literal 7z signature
    let enc = [
        0x37u8 ^ 0x5A,
        0x7Au8 ^ 0x5A,
        0xBCu8 ^ 0x5A,
        0xAFu8 ^ 0x5A,
        0x27u8 ^ 0x5A,
        0x1Cu8 ^ 0x5A,
    ];
    let mut out = [0u8; 6];
    for i in 0..6 {
        out[i] = enc[i] ^ 0x5A;
    }
    out
}

pub fn inspect_sfx_exe(exe_path: &Path) -> Result<SfxMeta, String> {
    let mut f = File::open(exe_path)
        .map_err(|e| format!("{}: {e}", tr("Ошибка открытия EXE", "Failed to open EXE")))?;
    let file_len = f
        .metadata()
        .map_err(|e| format!("{}: {e}", tr("Ошибка чтения размера EXE", "Failed to read EXE size")))?
        .len();

    let head_len = (file_len as usize).min(128 * 1024);
    let mut head = vec![0u8; head_len];
    f.read_exact(&mut head)
        .map_err(|e| format!("{}: {e}", tr("Ошибка чтения PE", "Failed to read PE header")))?;
    let pe_end = find_pe_end(&head)? as u64;

    if pe_end >= file_len {
        return Err(tr("Внутри SFX-файла не найден встроенный архив драйвера (.7z).", "Embedded driver archive (.7z) not found inside SFX executable.").to_string());
    }

    let scan_len = (file_len - pe_end).min(256 * 1024) as usize;
    let mut overlay = vec![0u8; scan_len];
    f.seek(SeekFrom::Start(pe_end))
        .map_err(|e| format!("Seek PE end failed: {e}"))?;
    f.read_exact(&mut overlay)
        .map_err(|e| format!("Read overlay failed: {e}"))?;

    let magic = decode_7z_magic();
    let rel_7z = overlay
        .windows(6)
        .position(|w| w == magic)
        .ok_or_else(|| tr("Сигнатура 7z архива не найдена после PE-заголовка.", "7z archive signature not found after PE overlay.").to_string())?;
    let archive_offset = pe_end + rel_7z as u64;

    if archive_offset + 32 > file_len {
        return Err(tr("Повреждён заголовок 7z в оверлее.", "Corrupted 7z header in SFX overlay.").to_string());
    }
    let mut hdr_7z = [0u8; 32];
    f.seek(SeekFrom::Start(archive_offset))
        .map_err(|e| format!("Seek 7z failed: {e}"))?;
    f.read_exact(&mut hdr_7z)
        .map_err(|e| format!("Read 7z StartHeader failed: {e}"))?;
    let next_offset = u64::from_le_bytes(hdr_7z[12..20].try_into().unwrap());
    let next_size = u64::from_le_bytes(hdr_7z[20..28].try_into().unwrap());
    let declared_len = 32u64
        .saturating_add(next_offset)
        .saturating_add(next_size);
    let max_avail = file_len - archive_offset;
    if declared_len > max_avail {
        return Err(tr(
            "Файл установщика повреждён или скачан не полностью (усечён 7z-архив).",
            "Installer executable is corrupted or incomplete (truncated 7z archive).",
        ).to_string());
    }
    let archive_len = declared_len;

    // Optional SFX config block between PE end and 7z signature: `;!@OFD@!1\n...\n;!@OFD_END@!`
    let mut overlay_ver: Option<String> = None;
    let sys_drv = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    let mut explicit_dir: Option<PathBuf> = None;

    let meta_slice = &overlay[..rel_7z];
    let meta_txt = String::from_utf8_lossy(meta_slice);
    let start_tag = std::str::from_utf8(OFD_MAGIC_START).unwrap_or(";!@OFD@!1");
    let end_tag = std::str::from_utf8(OFD_MAGIC_END).unwrap_or(";!@OFD_END@!");
    if let Some(start) = meta_txt.find(start_tag) {
        let sub = &meta_txt[start..];
        let body = sub.split(end_tag).next().unwrap_or(sub);
        for line in body.lines() {
            let line = line.trim();
            if let Some(v) = line.strip_prefix("version=") {
                if !v.trim().is_empty() {
                    overlay_ver = Some(v.trim().to_string());
                }
            } else if let Some(d) = line.strip_prefix("install_dir=") {
                let expanded = expand_system_drive(d.trim());
                if !expanded.is_empty() {
                    explicit_dir = Some(PathBuf::from(expanded));
                }
            }
        }
    }
    let version = overlay_ver
        .or_else(|| parse_version_from_exe_name(exe_path))
        .ok_or_else(|| {
            tr(
                "В оверлее SFX и имени файла не найдена версия драйвера.",
                "Driver version missing in both SFX overlay metadata and executable filename.",
            )
            .to_string()
        })?;
    let install_dir = explicit_dir
        .unwrap_or_else(|| PathBuf::from(format!(r"{sys_drv}\NVIDIA\OpenFrankenDriver\{version}")));

    Ok(SfxMeta {
        version,
        install_dir,
        archive_offset,
        archive_len,
    })
}
