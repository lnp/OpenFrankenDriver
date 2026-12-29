//! Shared primitives for `open_franken_setup`:
//! IPC contracts, CLI flags, EN/RU localization, Win32 FFI structs, logging, GDI helpers, and AV lock retry.

#![allow(non_camel_case_types, non_snake_case, clippy::upper_case_acronyms)]

pub mod text {
    //! Shared UTF-16LE / UTF-8 decoding helpers for INFs and Windows console streams.

    /// Decode bytes as UTF-16LE if BOM (`0xFF 0xFE`) or odd-byte NUL heuristic matches.
    pub fn decode_utf16le_prefix(bytes: &[u8]) -> Option<String> {
        if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
            let u16s: Vec<u16> = bytes[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return Some(String::from_utf16_lossy(&u16s));
        }
        if (bytes.len() >= 8 && bytes[1] == 0 && bytes[3] == 0)
            || (bytes.len() >= 2
                && bytes.len() % 2 == 0
                && bytes.iter().skip(1).step_by(2).filter(|&&b| b == 0).count() > bytes.len() / 4)
        {
            let u16s: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return Some(String::from_utf16_lossy(&u16s));
        }
        None
    }

    pub fn decode_utf16le_or_utf8(bytes: &[u8]) -> String {
        decode_utf16le_prefix(bytes).unwrap_or_else(|| String::from_utf8_lossy(bytes).into_owned())
    }

    /// Strip `;` INF comments outside double quotes and trim surrounding whitespace.
    pub fn strip_inf_comment(line: &str) -> &str {
        let mut in_quotes = false;
        for (idx, b) in line.bytes().enumerate() {
            if b == b'"' {
                in_quotes = !in_quotes;
            } else if b == b';' && !in_quotes {
                return line[..idx].trim();
            }
        }
        line.trim()
    }

    /// Extract an executable path from a Windows Uninstall/Command string (quoted or unquoted `.exe ...`).
    pub fn parse_exe_path_from_cmd(raw: &str) -> Option<std::path::PathBuf> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let exe_part = if let Some(rest) = trimmed.strip_prefix('"') {
            rest.split('"').next().unwrap_or("")
        } else if let Some(idx) = trimmed.to_ascii_lowercase().find(".exe") {
            &trimmed[..idx + 4]
        } else {
            trimmed.split_whitespace().next().unwrap_or("")
        };
        let clean = exe_part.trim();
        (!clean.is_empty()).then(|| std::path::PathBuf::from(clean))
    }
}

pub mod constants {
    pub const SETUP_MUTEX: &str = r"Local\OpenFrankenDriver_SetupMutex";
    pub const SFX_UNPACK_MARKER: &str = ".ofd_sfx_unpack";
    pub const ARP_KEY_PATH: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OpenFrankenDriver";
    pub const APP_DIR_NAME: &str = "OpenFrankenDriver";
    pub const UNINSTALLER_EXE: &str = "uninstaller.exe";
    pub const OFD_MAGIC_START: &[u8] = b";!@OFD@!1";
    pub const OFD_MAGIC_END: &[u8] = b";!@OFD_END@!";
}

pub mod cli {
    //! Unified CLI flag parsing and parent/piped console output for subsystem=windows binaries.

    use crate::win_types::HANDLE;
    use std::ffi::c_void;
    use std::path::PathBuf;

    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;

    extern "system" {
        fn GetStdHandle(nStdHandle: u32) -> HANDLE;
        fn AttachConsole(dwProcessId: u32) -> i32;
        fn FreeConsole() -> i32;
        fn GetConsoleMode(hConsoleHandle: HANDLE, lpMode: *mut u32) -> i32;
        fn WriteConsoleW(
            hConsoleOutput: HANDLE,
            lpBuffer: *const u16,
            nNumberOfCharsToWrite: u32,
            lpNumberOfCharsWritten: *mut u32,
            lpReserved: *mut c_void,
        ) -> i32;
        fn WriteFile(
            hFile: HANDLE,
            lpBuffer: *const u8,
            nNumberOfBytesToWrite: u32,
            lpNumberOfBytesWritten: *mut u32,
            lpOverlapped: *mut c_void,
        ) -> i32;
    }

    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct CliArgs {
        pub silent: bool,
        pub uninstall: bool,
        pub clean: bool,
        pub no_clean: bool,
        pub nvpi: bool,
        pub no_nvpi: bool,
        pub allow_wu_drivers: bool,
        pub no_physx: bool,
        pub no_hdaudio: bool,
        pub no_nvcpl: bool,
        pub no_vcpp: bool,
        pub eac_compat: bool,
        pub dry_run: bool,
        pub validate_package: bool,
        pub verify_installed: bool,
        pub help: bool,
        pub version: bool,
        pub verify: bool,
        pub lang_is_ru: Option<bool>,
        pub package_dir: Option<PathBuf>,
        pub log_file: Option<PathBuf>,
        pub report_json: Option<PathBuf>,
        pub unknown: Vec<String>,
    }

    fn take_path_opt(args: &[String], idx: &mut usize, raw: &str, low: &str, names: &[&str]) -> Option<Result<PathBuf, ()>> {
        for name in names {
            if low == *name {
                if *idx + 1 < args.len() {
                    let v = args[*idx + 1].trim();
                    if !v.is_empty() {
                        *idx += 2;
                        return Some(Ok(PathBuf::from(v)));
                    }
                }
                *idx += 1;
                return Some(Err(()));
            }
            for sep in ['=', ':'] {
                let pref = format!("{name}{sep}");
                if low.starts_with(&pref) {
                    let v = raw[pref.len()..].trim();
                    *idx += 1;
                    if v.is_empty() {
                        return Some(Err(()));
                    }
                    return Some(Ok(PathBuf::from(v)));
                }
            }
        }
        None
    }

    /// Parse command-line arguments (excluding `argv[0]`), validating known OpenFrankenDriver flags.
    pub fn parse_cli_args(args: &[String], allow_verify: bool) -> CliArgs {
        let mut out = CliArgs::default();
        let mut i = 0usize;
        while i < args.len() {
            let raw = args[i].trim();
            if raw.is_empty() {
                i += 1;
                continue;
            }
            let low = raw.to_ascii_lowercase();
            if matches!(low.as_str(), "--lang" | "-lang" | "/lang") {
                if i + 1 < args.len() {
                    let next = args[i + 1].trim().to_ascii_lowercase();
                    if next.starts_with("en") {
                        out.lang_is_ru = Some(false);
                        i += 2;
                        continue;
                    }
                    if next.starts_with("ru") {
                        out.lang_is_ru = Some(true);
                        i += 2;
                        continue;
                    }
                }
                out.unknown.push(raw.to_string());
                i += 1;
                continue;
            }
            if low.starts_with("--lang=")
                || low.starts_with("-lang=")
                || low.starts_with("/lang=")
                || low.starts_with("--lang:")
                || low.starts_with("-lang:")
                || low.starts_with("/lang:")
            {
                let val = low.split_once(['=', ':']).map(|x| x.1).unwrap_or("");
                if val.starts_with("en") {
                    out.lang_is_ru = Some(false);
                } else if val.starts_with("ru") {
                    out.lang_is_ru = Some(true);
                } else {
                    out.unknown.push(raw.to_string());
                }
                i += 1;
                continue;
            }

            if let Some(res) = take_path_opt(args, &mut i, raw, &low, &["--package-dir", "/package-dir"]) {
                match res {
                    Ok(p) => out.package_dir = Some(p),
                    Err(()) => out.unknown.push(raw.to_string()),
                }
                continue;
            }
            if let Some(res) = take_path_opt(args, &mut i, raw, &low, &["--log-file", "/log-file"]) {
                match res {
                    Ok(p) => out.log_file = Some(p),
                    Err(()) => out.unknown.push(raw.to_string()),
                }
                continue;
            }
            if let Some(res) = take_path_opt(args, &mut i, raw, &low, &["--report-json", "/report-json"]) {
                match res {
                    Ok(p) => out.report_json = Some(p),
                    Err(()) => out.unknown.push(raw.to_string()),
                }
                continue;
            }

            match low.as_str() {
                "--silent" | "-silent" | "-s" | "/s" | "/silent" | "/q" => out.silent = true,
                "--uninstall" | "-uninstall" | "/uninstall" => out.uninstall = true,
                "--clean" | "-clean" | "/clean" => out.clean = true,
                "--no-clean" | "--upgrade" | "/no-clean" | "/upgrade" => out.no_clean = true,
                "--nvpi" | "-nvpi" | "/nvpi" => out.nvpi = true,
                "--no-nvpi" | "/no-nvpi" => out.no_nvpi = true,
                "--no-wu-block" | "--allow-wu-drivers" | "/no-wu-block" | "/allow-wu-drivers" => {
                    out.allow_wu_drivers = true
                }
                "--no-physx" | "/no-physx" => out.no_physx = true,
                "--no-hdaudio" | "/no-hdaudio" => out.no_hdaudio = true,
                "--no-nvcpl" | "/no-nvcpl" => out.no_nvcpl = true,
                "--no-vcpp" | "/no-vcpp" => out.no_vcpp = true,
                "--eac-compat" | "/eac-compat" => out.eac_compat = true,
                "--dry-run" | "-dry-run" | "/dry-run" => out.dry_run = true,
                "--validate-package" | "/validate-package" => out.validate_package = true,
                "--verify-installed" | "/verify-installed" => out.verify_installed = true,
                "--help" | "-help" | "-h" | "/h" | "/?" => out.help = true,
                "--version" | "-version" | "-v" | "/version" => out.version = true,
                "--verify" | "/verify" if allow_verify => out.verify = true,
                _ => out.unknown.push(raw.to_string()),
            }
            i += 1;
        }
        out
    }

    /// Returns true if parsed CLI flags contain mutually exclusive modes or options.
    pub fn cli_has_conflict(cli: &CliArgs) -> bool {
        (cli.verify && (cli.validate_package || cli.verify_installed || cli.uninstall || cli.dry_run))
            || (cli.validate_package && (cli.verify_installed || cli.uninstall || cli.dry_run))
            || (cli.verify_installed && (cli.uninstall || cli.dry_run))
            || (cli.nvpi && cli.no_nvpi)
            || (cli.clean && cli.no_clean)
            || ((cli.clean || cli.no_clean) && cli.uninstall)
            || (cli.eac_compat
                && (cli.silent || cli.uninstall || cli.verify || cli.validate_package || cli.verify_installed))
    }

    /// Resolve relative `--log-file`, `--report-json`, and `--package-dir` arguments against `base_dir` before forwarding to another working directory.
    pub fn resolve_forwarded_cli_paths(args: &[String], base_dir: &std::path::Path) -> Vec<String> {
        const PATH_FLAGS: [&str; 6] = [
            "--log-file",
            "/log-file",
            "--report-json",
            "/report-json",
            "--package-dir",
            "/package-dir",
        ];
        let absolutize = |val: &str| -> String {
            let p = std::path::Path::new(val);
            if p.is_absolute() {
                val.to_string()
            } else {
                base_dir.join(p).to_string_lossy().into_owned()
            }
        };

        let mut out = Vec::with_capacity(args.len());
        let mut i = 0usize;
        while i < args.len() {
            let raw = &args[i];
            let trimmed = raw.trim();
            let low = trimmed.to_ascii_lowercase();
            let mut handled = false;
            for flag in PATH_FLAGS {
                if low == flag {
                    if i + 1 < args.len() {
                        let next_trim = args[i + 1].trim();
                        if !next_trim.is_empty() {
                            out.push(raw.clone());
                            out.push(absolutize(next_trim));
                            i += 2;
                            handled = true;
                            break;
                        }
                    }
                } else {
                    for sep in ['=', ':'] {
                        let pref = format!("{flag}{sep}");
                        if low.starts_with(&pref) {
                            let val = trimmed[pref.len()..].trim();
                            if !val.is_empty() {
                                out.push(format!("{}{}", &trimmed[..pref.len()], absolutize(val)));
                            } else {
                                out.push(raw.clone());
                            }
                            i += 1;
                            handled = true;
                            break;
                        }
                    }
                    if handled {
                        break;
                    }
                }
            }
            if !handled {
                out.push(raw.clone());
                i += 1;
            }
        }
        out
    }

    /// Write text to standard output pipe (UTF-8) or interactive Win32 console (UTF-16 via WriteConsoleW).
    pub fn write_console(text: &str) -> bool {
        let normalized = if text.ends_with('\n') {
            text.to_string()
        } else {
            format!("{text}\r\n")
        };
        unsafe {
            let mut h = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut attached = false;
            if !crate::win_types::OwnedHandle::is_valid_raw(h) {
                if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
                    attached = true;
                    h = GetStdHandle(STD_OUTPUT_HANDLE);
                }
            }
            let ok = if crate::win_types::OwnedHandle::is_valid_raw(h) {
                let mut mode: u32 = 0;
                if GetConsoleMode(h, &mut mode) != 0 {
                    let wide: Vec<u16> = normalized.encode_utf16().collect();
                    let mut written: u32 = 0;
                    WriteConsoleW(h, wide.as_ptr(), wide.len() as u32, &mut written, std::ptr::null_mut()) != 0
                } else {
                    let bytes = normalized.as_bytes();
                    let mut written: u32 = 0;
                    WriteFile(h, bytes.as_ptr(), bytes.len() as u32, &mut written, std::ptr::null_mut()) != 0
                }
            } else {
                false
            };
            if attached {
                FreeConsole();
            }
            ok
        }
    }

    pub fn json_escape(s: &str) -> String {
        let mut out = String::with_capacity(s.len() + 8);
        for ch in s.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push(' '),
                c => out.push(c),
            }
        }
        out
    }

    pub fn write_json_report(
        report_path: Option<&std::path::Path>,
        mode: &str,
        ok: bool,
        exit_code: i32,
        driver_version: &str,
        details: &[(&str, String)],
        errors: &[String],
    ) {
        let Some(path) = report_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let det_json: String = details
            .iter()
            .map(|(k, v)| format!("    \"{}\": \"{}\"", json_escape(k), json_escape(v)))
            .collect::<Vec<_>>()
            .join(",\n");
        let err_json: String = errors
            .iter()
            .map(|e| format!("    \"{}\"", json_escape(e)))
            .collect::<Vec<_>>()
            .join(",\n");
        let body = format!(
            "{{\n  \"mode\": \"{}\",\n  \"ok\": {},\n  \"exit_code\": {},\n  \"driver_version\": \"{}\",\n  \"details\": {{\n{}\n  }},\n  \"errors\": [\n{}\n  ]\n}}\n",
            json_escape(mode),
            if ok { "true" } else { "false" },
            exit_code,
            json_escape(driver_version),
            det_json,
            err_json,
        );
        if let Err(e) = std::fs::write(path, body) {
            crate::logging::log_line(&format!("WARNING: Failed to write --report-json {}: {e}", path.display()));
        }
    }
}

pub mod i18n {
    use std::sync::atomic::{AtomicBool, Ordering};

    static LANG_IS_RU: AtomicBool = AtomicBool::new(true);

    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }

    /// Apply explicit `--lang=en|ru` override or detect Windows UI language (primary LANG_RUSSIAN = 0x19).
    pub fn init_from_lang(lang_is_ru: Option<bool>) {
        if let Some(is_ru) = lang_is_ru {
            LANG_IS_RU.store(is_ru, Ordering::Relaxed);
            return;
        }
        let lcid = unsafe { GetUserDefaultUILanguage() };
        LANG_IS_RU.store((lcid & 0x03FF) == 0x19, Ordering::Relaxed);
    }

    #[inline]
    pub fn is_ru() -> bool {
        LANG_IS_RU.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn tr(ru: &'static str, en: &'static str) -> &'static str {
        if is_ru() { ru } else { en }
    }
}

pub mod win_types {
    use std::ffi::c_void;

    pub type HWND = *mut c_void;
    pub type HINSTANCE = *mut c_void;
    pub type HICON = *mut c_void;
    pub type HCURSOR = *mut c_void;
    pub type HBRUSH = *mut c_void;
    pub type HDC = *mut c_void;
    pub type HBITMAP = *mut c_void;
    pub type HGDIOBJ = *mut c_void;
    pub type HFONT = *mut c_void;
    pub type HPEN = *mut c_void;
    pub type HANDLE = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct RECT {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    impl RECT {
        #[inline]
        pub fn contains(&self, x: i32, y: i32) -> bool {
            x >= self.left && x < self.right && y >= self.top && y < self.bottom
        }
        #[inline]
        pub fn w(self) -> i32 {
            self.right - self.left
        }
        #[inline]
        pub fn h(self) -> i32 {
            self.bottom - self.top
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct POINT {
        pub x: i32,
        pub y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct POINTF {
        pub x: f32,
        pub y: f32,
    }

    #[repr(C)]
    pub struct BitmapInfoHeader {
        pub bi_size: u32,
        pub bi_width: i32,
        pub bi_height: i32,
        pub bi_planes: u16,
        pub bi_bit_count: u16,
        pub bi_compression: u32,
        pub bi_size_image: u32,
        pub bi_x_pels: i32,
        pub bi_y_pels: i32,
        pub bi_clr_used: u32,
        pub bi_clr_important: u32,
    }

    #[repr(C)]
    pub struct BitmapInfo {
        pub bmi_header: BitmapInfoHeader,
        pub bmi_colors: [u32; 3],
    }

    #[repr(C)]
    pub struct MONITORINFO {
        pub cbSize: u32,
        pub rcMonitor: RECT,
        pub rcWork: RECT,
        pub dwFlags: u32,
    }

    #[repr(C)]
    pub struct MSG {
        pub hwnd: HWND,
        pub message: u32,
        pub wParam: usize,
        pub lParam: isize,
        pub time: u32,
        pub pt: POINT,
    }

    #[repr(C)]
    pub struct WNDCLASSEXW {
        pub cbSize: u32,
        pub style: u32,
        pub lpfnWndProc: Option<unsafe extern "system" fn(HWND, u32, usize, isize) -> isize>,
        pub cbClsExtra: i32,
        pub cbWndExtra: i32,
        pub hInstance: HINSTANCE,
        pub hIcon: HICON,
        pub hCursor: HCURSOR,
        pub hbrBackground: HBRUSH,
        pub lpszMenuName: *const u16,
        pub lpszClassName: *const u16,
        pub hIconSm: HICON,
    }

    #[repr(C)]
    pub struct PAINTSTRUCT {
        pub hdc: HDC,
        pub fErase: i32,
        pub rcPaint: RECT,
        pub fRestore: i32,
        pub fIncUpdate: i32,
        pub rgbReserved: [u8; 32],
    }

    #[repr(C)]
    pub struct CREATESTRUCT {
        pub lpCreateParams: *mut c_void,
        pub hInstance: HINSTANCE,
        pub hMenu: *mut c_void,
        pub hwndParent: HWND,
        pub cy: i32,
        pub cx: i32,
        pub y: i32,
        pub x: i32,
        pub style: i32,
        pub lpszName: *const u16,
        pub lpszClass: *const u16,
        pub dwExStyle: u32,
    }

    #[inline]
    pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
        (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
    }

    #[inline]
    pub const fn argb(a: u8, r: u8, g: u8, b: u8) -> u32 {
        ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
    }

    #[inline]
    pub fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    #[inline]
    pub fn from_wide(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    extern "system" {
        fn CloseHandle(hObject: HANDLE) -> i32;
    }

    /// RAII wrapper around a Win32 `HANDLE` that closes valid handles (`!= null` and `!= -1`) on drop.
    pub struct OwnedHandle(HANDLE);

    impl OwnedHandle {
        #[inline]
        pub fn new(raw: HANDLE) -> Option<Self> {
            if Self::is_valid_raw(raw) {
                Some(Self(raw))
            } else {
                None
            }
        }

        #[inline]
        pub fn is_valid_raw(raw: HANDLE) -> bool {
            !raw.is_null() && raw != (-1isize as HANDLE)
        }
    }

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if Self::is_valid_raw(self.0) {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }
}

pub mod gdi_shared {
    use std::ffi::c_void;

    use crate::win_types::{to_wide, HBITMAP, HDC, HFONT, HGDIOBJ, HPEN, HWND, MONITORINFO, POINT, RECT};

    pub const KATA_5X7_16: [[u8; 7]; 16] = [
        [0b11111, 0b10000, 0b10010, 0b00010, 0b00010, 0b00100, 0b01000],
        [0b00010, 0b00110, 0b01010, 0b10010, 0b00010, 0b00010, 0b00010],
        [0b00100, 0b11111, 0b10001, 0b10000, 0b10000, 0b01000, 0b00110],
        [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b11111],
        [0b00100, 0b11111, 0b10100, 0b10100, 0b10100, 0b10010, 0b01001],
        [0b00100, 0b11111, 0b00100, 0b11111, 0b00100, 0b00110, 0b01100],
        [0b11111, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        [0b01010, 0b11111, 0b01010, 0b01010, 0b01000, 0b00100, 0b00010],
        [0b01010, 0b01010, 0b01010, 0b00010, 0b00010, 0b00100, 0b01000],
        [0b00001, 0b00001, 0b00001, 0b00001, 0b00010, 0b00100, 0b11000],
        [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10100, 0b00011],
        [0b00100, 0b01111, 0b10100, 0b00100, 0b00100, 0b00100, 0b01100],
        [0b11111, 0b00001, 0b11110, 0b00001, 0b00001, 0b00010, 0b01100],
        [0b00100, 0b00100, 0b11111, 0b00100, 0b01010, 0b10001, 0b00000],
        [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        [0b11110, 0b00010, 0b00010, 0b01110, 0b00010, 0b00010, 0b11111],
    ];

    extern "system" {
        fn MonitorFromWindow(hwnd: HWND, dwFlags: u32) -> *mut c_void;
        fn MonitorFromRect(lprc: *const RECT, dwFlags: u32) -> *mut c_void;
        fn GetMonitorInfoW(hMonitor: *mut c_void, lpmi: *mut MONITORINFO) -> i32;
        fn SystemParametersInfoW(uiAction: u32, uiParam: u32, pvParam: *mut c_void, fWinIni: u32) -> i32;
        fn GetSystemMetrics(nIndex: i32) -> i32;
        fn SetBkColor(hdc: HDC, color: u32) -> u32;
        fn ExtTextOutW(
            hdc: HDC, x: i32, y: i32, options: u32, lprect: *const RECT,
            lpString: *const u16, c: u32, lpDx: *const i32,
        ) -> i32;
        fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
        fn DeleteObject(ho: HGDIOBJ) -> i32;
        fn CreatePen(iStyle: i32, cWidth: i32, color: u32) -> HPEN;
        fn MoveToEx(hdc: HDC, x: i32, y: i32, lppt: *mut POINT) -> i32;
        fn LineTo(hdc: HDC, x: i32, y: i32) -> i32;
        fn SetTextColor(hdc: HDC, color: u32) -> u32;
        fn DrawTextW(hdc: HDC, lpchText: *const u16, cchText: i32, lprc: *mut RECT, format: u32) -> i32;
        fn GetTextExtentPoint32W(hdc: HDC, lpString: *const u16, c: i32, psizl: *mut POINT) -> i32;
        fn GetDpiForWindow(hwnd: HWND) -> u32;
        fn TrackMouseEvent(lpEventTrack: *mut TrackMouseEvent) -> i32;
        fn MessageBoxW(hWnd: HWND, lpText: *const u16, lpCaption: *const u16, uType: u32) -> i32;
        fn CreateCompatibleDC(hdc: HDC) -> HDC;
        fn DeleteDC(hdc: HDC) -> i32;
        fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
        fn BitBlt(
            hdc: HDC, x: i32, y: i32, cx: i32, cy: i32,
            hdcSrc: HDC, x1: i32, y1: i32, rop: u32,
        ) -> i32;
        fn SetBkMode(hdc: HDC, mode: i32) -> i32;
    }

    pub fn show_error_box_owned(hwnd: HWND, title: &str, msg: &str) {
        unsafe {
            MessageBoxW(
                hwnd,
                to_wide(msg).as_ptr(),
                to_wide(title).as_ptr(),
                0x0000_0010, /* MB_OK | MB_ICONERROR */
            );
        }
    }

    pub fn show_error_box(title: &str, msg: &str) {
        show_error_box_owned(std::ptr::null_mut(), title, msg);
    }

    pub fn confirm_yesno_warning_box(hwnd: HWND, title: &str, msg: &str) -> bool {
        const MB_YESNO: u32 = 0x0000_0004;
        const MB_ICONWARNING: u32 = 0x0000_0030;
        const MB_DEFBUTTON2: u32 = 0x0000_0100;
        const IDYES: i32 = 6;
        unsafe {
            MessageBoxW(
                hwnd,
                to_wide(msg).as_ptr(),
                to_wide(title).as_ptr(),
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            ) == IDYES
        }
    }

    /// Reusable offscreen GDI bitmap backbuffer shared by setup and SFX windows.
    pub struct BackBuffer {
        mem_dc: HDC,
        bmp: HBITMAP,
        w: i32,
        h: i32,
    }

    impl Default for BackBuffer {
        fn default() -> Self {
            Self {
                mem_dc: std::ptr::null_mut(),
                bmp: std::ptr::null_mut(),
                w: 0,
                h: 0,
            }
        }
    }

    impl BackBuffer {
        pub unsafe fn clear(&mut self) {
            if !self.bmp.is_null() {
                DeleteObject(self.bmp as HGDIOBJ);
                self.bmp = std::ptr::null_mut();
            }
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
                self.mem_dc = std::ptr::null_mut();
            }
            self.w = 0;
            self.h = 0;
        }

        pub unsafe fn paint_frame<F>(&mut self, hdc_screen: HDC, cw: i32, ch: i32, draw: F) -> bool
        where
            F: FnOnce(HDC),
        {
            if self.mem_dc.is_null() {
                let dc = CreateCompatibleDC(hdc_screen);
                if dc.is_null() {
                    return false;
                }
                self.mem_dc = dc;
            }
            if self.bmp.is_null() || self.w != cw || self.h != ch {
                if !self.bmp.is_null() {
                    DeleteObject(self.bmp as HGDIOBJ);
                    self.bmp = std::ptr::null_mut();
                }
                let fresh = CreateCompatibleBitmap(hdc_screen, cw, ch);
                if fresh.is_null() {
                    return false;
                }
                self.bmp = fresh;
                self.w = cw;
                self.h = ch;
            }
            let old_bmp = SelectObject(self.mem_dc, self.bmp as HGDIOBJ);
            SetBkMode(self.mem_dc, 1 /* TRANSPARENT */);
            draw(self.mem_dc);
            BitBlt(hdc_screen, 0, 0, cw, ch, self.mem_dc, 0, 0, 0x00CC_0020 /* SRCCOPY */);
            SelectObject(self.mem_dc, old_bmp);
            true
        }
    }

    impl Drop for BackBuffer {
        fn drop(&mut self) {
            unsafe {
                self.clear();
            }
        }
    }

    /// Returns `true` when `WM_SETTINGCHANGE` carries `lParam == "Environment"` (no work-area change).
    pub unsafe fn is_wm_settingchange_env(wparam: usize, lparam: isize) -> bool {
        if wparam != 0 || lparam == 0 {
            return false;
        }
        const ENV_W: [u16; 11] = [
            b'E' as u16, b'n' as u16, b'v' as u16, b'i' as u16, b'r' as u16, b'o' as u16,
            b'n' as u16, b'm' as u16, b'e' as u16, b'n' as u16, b't' as u16,
        ];
        let ptr = lparam as *const u16;
        for (i, &ch) in ENV_W.iter().enumerate() {
            if (*ptr.add(i) | 0x20) != (ch | 0x20) {
                return false;
            }
        }
        *ptr.add(ENV_W.len()) == 0
    }

    #[repr(C)]
    struct TrackMouseEvent {
        cb_size: u32,
        dw_flags: u32,
        hwnd_track: HWND,
        dw_hover_time: u32,
    }

    /// Arm `WM_MOUSELEAVE` tracking on `hwnd` so hover highlights clear when moving to caption or outside the window.
    pub unsafe fn track_mouse_leave(hwnd: HWND) {
        let mut tme = TrackMouseEvent {
            cb_size: std::mem::size_of::<TrackMouseEvent>() as u32,
            dw_flags: 0x0000_0002, // TME_LEAVE
            hwnd_track: hwnd,
            dw_hover_time: 0xFFFF_FFFF, // HOVER_DEFAULT
        };
        TrackMouseEvent(&mut tme);
    }

    pub unsafe fn fill_rect_opaque(hdc: HDC, rc: RECT, color: u32) {
        SetBkColor(hdc, color);
        ExtTextOutW(hdc, 0, 0, 0x0002 /* ETO_OPAQUE */, &rc, std::ptr::null(), 0, std::ptr::null());
    }

    pub unsafe fn draw_close_x_glyph(hdc: HDC, rc: RECT, half: i32, stroke: i32, color: u32) {
        let pen = CreatePen(0 /* PS_SOLID */, stroke.max(1), color);
        let old_p = SelectObject(hdc, pen as HGDIOBJ);
        let mx = (rc.left + rc.right) / 2;
        let my = (rc.top + rc.bottom) / 2;
        MoveToEx(hdc, mx - half, my - half, std::ptr::null_mut());
        LineTo(hdc, mx + half + 1, my + half + 1);
        MoveToEx(hdc, mx + half, my - half, std::ptr::null_mut());
        LineTo(hdc, mx - half - 1, my + half + 1);
        SelectObject(hdc, old_p);
        DeleteObject(pen as HGDIOBJ);
    }

    pub unsafe fn text_width(hdc: HDC, font: HFONT, text: &str) -> i32 {
        let old = SelectObject(hdc, font as HGDIOBJ);
        let wide: Vec<u16> = text.encode_utf16().collect();
        let mut sz = POINT { x: 0, y: 0 };
        if !wide.is_empty() {
            GetTextExtentPoint32W(hdc, wide.as_ptr(), wide.len() as i32, &mut sz);
        }
        SelectObject(hdc, old);
        sz.x
    }

    pub unsafe fn draw_text_w(hdc: HDC, text: &str, mut rc: RECT, font: HFONT, color: u32, flags: u32) {
        let old = SelectObject(hdc, font as HGDIOBJ);
        SetTextColor(hdc, color);
        let wide = to_wide(text);
        DrawTextW(hdc, wide.as_ptr(), -1, &mut rc, flags);
        SelectObject(hdc, old);
    }

    pub unsafe fn get_monitor_work_area(hwnd: HWND) -> RECT {
        if !hwnd.is_null() {
            let hmon = MonitorFromWindow(hwnd, 2);
            if !hmon.is_null() {
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(hmon, &mut mi) != 0 && mi.rcWork.w() > 0 && mi.rcWork.h() > 0 {
                    return mi.rcWork;
                }
            }
        }
        let mut work = RECT::default();
        if SystemParametersInfoW(0x0030, 0, &mut work as *mut RECT as *mut c_void, 0) != 0
            && work.w() > 0
            && work.h() > 0
        {
            return work;
        }
        RECT {
            left: 0,
            top: 0,
            right: GetSystemMetrics(0).max(640),
            bottom: GetSystemMetrics(1).max(480),
        }
    }

    pub unsafe fn get_monitor_work_area_for_rect(hwnd: HWND, rc: *const RECT) -> RECT {
        if !rc.is_null() {
            let hmon = MonitorFromRect(rc, 2 /* MONITOR_DEFAULTTONEAREST */);
            if !hmon.is_null() {
                let mut mi: MONITORINFO = std::mem::zeroed();
                mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
                if GetMonitorInfoW(hmon, &mut mi) != 0 && mi.rcWork.w() > 0 && mi.rcWork.h() > 0 {
                    return mi.rcWork;
                }
            }
        }
        get_monitor_work_area(hwnd)
    }

    pub fn clamp_dpi_for_canvas(raw_dpi: i32, work_rc: RECT, base_w: i32, base_h: i32, min_dpi: i32) -> i32 {
        let raw = if raw_dpi > 0 { raw_dpi } else { 96 };
        let max_w = (work_rc.w().max(320) * 94 * 96) / (100 * base_w);
        let max_h = (work_rc.h().max(180) * 94 * 96) / (100 * base_h);
        raw.min(max_w.min(max_h).max(min_dpi)).max(min_dpi)
    }

    pub unsafe fn get_dpi_for_window(hwnd: HWND) -> i32 {
        let dpi = if !hwnd.is_null() { GetDpiForWindow(hwnd) as i32 } else { 0 };
        if dpi > 0 { dpi } else { 96 }
    }
}

pub mod logging {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::path::PathBuf;
    use std::sync::Mutex;

    use crate::retry::retry_io;
    use crate::win_types::{from_wide, to_wide, HANDLE, HWND};

    const MAX_LIVE_LOG_BYTES: usize = 512 * 1024;
    const CSIDL_COMMON_APPDATA: i32 = 0x0023;
    const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
    static LOG_LOCK: Mutex<()> = Mutex::new(());
    static LIVE_LOG: Mutex<String> = Mutex::new(String::new());
    static LOG_PATH_CACHE: Mutex<Option<PathBuf>> = Mutex::new(None);

    extern "system" {
        fn SHGetFolderPathW(hwnd: HWND, csidl: i32, hToken: HANDLE, dwFlags: u32, pszPath: *mut u16) -> i32;
        fn CreateMutexW(lpMutexAttributes: *const std::ffi::c_void, bInitialOwner: i32, lpName: *const u16) -> HANDLE;
        fn GetLastError() -> u32;
    }

    pub fn sh_folder_path(csidl: i32) -> Option<PathBuf> {
        let mut buf = [0u16; 320];
        let hr = unsafe { SHGetFolderPathW(std::ptr::null_mut(), csidl, std::ptr::null_mut(), 0, buf.as_mut_ptr()) };
        if hr == 0 {
            let s = from_wide(&buf);
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
        None
    }

    pub fn program_data_dir() -> PathBuf {
        sh_folder_path(CSIDL_COMMON_APPDATA)
            .or_else(|| std::env::var_os("ProgramData").map(PathBuf::from))
            .unwrap_or_else(|| {
                let sys_drv = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
                PathBuf::from(format!(r"{sys_drv}\ProgramData"))
            })
    }

    pub fn set_custom_log_path(path: impl Into<PathBuf>) {
        let p = path.into();
        if let Some(parent) = p.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let mut g = LOG_PATH_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        *g = Some(p);
    }

    pub fn log_file_path() -> PathBuf {
        let mut g = LOG_PATH_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref cached) = *g {
            return cached.clone();
        }
        let dir = program_data_dir().join(crate::constants::APP_DIR_NAME);
        let resolved = if fs::create_dir_all(&dir).is_ok() {
            dir.join("setup.log")
        } else {
            std::env::temp_dir().join("OpenFrankenDriver_setup.log")
        };
        *g = Some(resolved.clone());
        resolved
    }

    pub fn log_line(msg: &str) {
        let _g = LOG_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let formatted = format!("[{secs}] {msg}");
        {
            let mut live = LIVE_LOG.lock().unwrap_or_else(|e| e.into_inner());
            live.push_str(&formatted);
            live.push_str("\r\n");
            if live.len() > MAX_LIVE_LOG_BYTES {
                let mut cut = live.len() / 2;
                while cut < live.len() && !live.is_char_boundary(cut) {
                    cut += 1;
                }
                if let Some(rel) = live[cut..].find('\n') {
                    live.drain(..cut + rel + 1);
                } else {
                    live.drain(..cut);
                }
            }
        }
        let path = log_file_path();
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() > MAX_LOG_BYTES {
                let prev = path.with_extension("log.prev");
                let _ = fs::rename(&path, prev);
            }
        }
        let _ = retry_io(|| {
            let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
            writeln!(f, "{formatted}")?;
            f.flush()
        });
    }

    pub fn reset_session_log(header_lines: &[String]) {
        {
            let mut live = LIVE_LOG.lock().unwrap_or_else(|e| e.into_inner());
            live.clear();
        }
        for line in header_lines {
            log_line(line);
        }
    }

    pub fn get_live_log_text() -> String {
        let live = LIVE_LOG.lock().unwrap_or_else(|e| e.into_inner());
        if !live.is_empty() {
            return live.clone();
        }
        drop(live);
        fs::read_to_string(log_file_path()).unwrap_or_default()
    }

    pub fn acquire_single_instance_mutex(name: &str) -> Result<crate::win_types::OwnedHandle, ()> {
        let w = to_wide(name);
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, w.as_ptr());
            let Some(owned) = crate::win_types::OwnedHandle::new(h) else {
                return Err(());
            };
            if GetLastError() == 183 /* ERROR_ALREADY_EXISTS */ {
                return Err(());
            }
            Ok(owned)
        }
    }

    pub fn program_files_64() -> std::path::PathBuf {
        std::env::var_os("ProgramW6432")
            .or_else(|| std::env::var_os("ProgramFiles"))
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Program Files"))
    }

    pub fn program_files_x86() -> std::path::PathBuf {
        std::env::var_os("ProgramFiles(x86)")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Program Files (x86)"))
    }
}

pub mod retry {
    use std::io;
    use std::thread;
    use std::time::Duration;

    pub fn is_transient_win_lock(err: &io::Error) -> bool {
        err.kind() == io::ErrorKind::PermissionDenied
            || matches!(err.raw_os_error(), Some(5 | 32 | 33))
    }

    pub fn retry_io<T, F>(mut op: F) -> io::Result<T>
    where
        F: FnMut() -> io::Result<T>,
    {
        let mut delay_ms = 25u64;
        for attempt in 0..6 {
            match op() {
                Ok(v) => return Ok(v),
                Err(e) if attempt < 5 && is_transient_win_lock(&e) => {
                    thread::sleep(Duration::from_millis(delay_ms));
                    delay_ms *= 2;
                }
            Err(e) => return Err(e),
            }
        }
        unreachable!()
    }
}

pub mod fs_win {
    use std::fs;
    use std::path::Path;

    use crate::retry::retry_io;
    use crate::win_types::to_wide;

    extern "system" {
        fn SetFileAttributesW(lpFileName: *const u16, dwFileAttributes: u32) -> i32;
        fn MoveFileExW(lpExistingFileName: *const u16, lpNewFileName: *const u16, dwFlags: u32) -> i32;
    }

    pub fn is_reparse_point(path: &Path) -> bool {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        fs::symlink_metadata(path)
            .map(|m| m.file_type().is_symlink() || (m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0)
            .unwrap_or(false)
    }

    pub fn is_real_dir(path: &Path) -> bool {
        fs::symlink_metadata(path)
            .map(|m| m.file_type().is_dir() && !is_reparse_point(path))
            .unwrap_or(false)
    }

    pub fn clear_readonly_if_exists(path: &Path) {
        if is_reparse_point(path) {
            return;
        }
        if path.exists() {
            const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
            let w = to_wide(&path.to_string_lossy());
            unsafe {
                let _ = SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_NORMAL);
            }
        }
    }

    pub fn clear_readonly_tree(dir: &Path) {
        if !is_real_dir(dir) {
            return;
        }
        if let Ok(entries) = fs::read_dir(dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if is_reparse_point(&p) {
                    continue;
                }
                clear_readonly_if_exists(&p);
                if is_real_dir(&p) {
                    clear_readonly_tree(&p);
                }
            }
        }
    }

    pub fn remove_dir_tree_clearing_readonly(dir: &Path, skip: Option<&Path>) -> bool {
        if !is_real_dir(dir) {
            return false;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            return false;
        };
        let mut all_ok = true;
        for ent in entries.flatten() {
            let p = ent.path();
            if skip == Some(p.as_path()) {
                continue;
            }
            if is_reparse_point(&p) {
                if retry_io(|| fs::remove_dir(&p)).is_err() && retry_io(|| fs::remove_file(&p)).is_err() {
                    all_ok = false;
                }
                continue;
            }
            clear_readonly_if_exists(&p);
            if is_real_dir(&p) {
                if !remove_dir_tree_clearing_readonly(&p, None) || retry_io(|| fs::remove_dir(&p)).is_err() {
                    all_ok = false;
                }
            } else if retry_io(|| fs::remove_file(&p)).is_err() {
                all_ok = false;
            }
        }
        all_ok
    }

    /// Clear ReadOnly and remove a file or NTFS junction/reparse point (without following targets) with sharing-violation retry.
    pub fn remove_file_clearing_readonly(path: &Path) -> std::io::Result<()> {
        if is_reparse_point(path) {
            return retry_io(|| fs::remove_dir(path).or_else(|_| fs::remove_file(path)));
        }
        clear_readonly_if_exists(path);
        retry_io(|| fs::remove_file(path))
    }

    /// Safely remove a file, directory tree, or NTFS reparse point while clearing ReadOnly attributes and retrying transient locks.
    pub fn remove_dir_all_clearing_readonly(path: &Path) -> std::io::Result<()> {
        let meta = fs::symlink_metadata(path)?;
        if is_reparse_point(path) {
            return retry_io(|| fs::remove_dir(path).or_else(|_| fs::remove_file(path)));
        }
        if !meta.is_dir() {
            return remove_file_clearing_readonly(path);
        }
        clear_readonly_if_exists(path);
        let _ = remove_dir_tree_clearing_readonly(path, None);
        retry_io(|| fs::remove_dir(path))
    }

    pub fn nvidia_root_grandparent(parent: &Path) -> Option<&Path> {
        parent.parent().filter(|g| {
            g.file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.eq_ignore_ascii_case("NVIDIA"))
                .unwrap_or(false)
        })
    }

    pub fn dir_only_contains_child(parent: &Path, child: &Path) -> bool {
        fs::read_dir(parent)
            .map(|it| {
                it.flatten().all(|e| {
                    e.path()
                        .file_name()
                        .and_then(|n| n.to_str())
                        .zip(child.file_name().and_then(|n| n.to_str()))
                        .map(|(a, b)| a.eq_ignore_ascii_case(b))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    }

    fn is_protected_parent_dir(p: &Path) -> bool {
        let norm = p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_ascii_lowercase();
        if norm.is_empty() || norm.ends_with(':') {
            return true;
        }
        let env_temp = std::env::temp_dir()
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase();
        if norm == env_temp {
            return true;
        }
        matches!(
            p.file_name().and_then(|n| n.to_str()).map(|s| s.to_ascii_lowercase()).as_deref(),
            Some("temp" | "tmp" | "windows" | "users" | "programdata" | "program files" | "program files (x86)")
        )
    }

    pub fn prune_empty_nvidia_ancestors(dir: &Path) {
        if let Some(parent) = dir.parent() {
            if !is_protected_parent_dir(parent) && fs::remove_dir(parent).is_ok() {
                if let Some(gp) = nvidia_root_grandparent(parent) {
                    let _ = fs::remove_dir(gp);
                }
            }
        }
    }

    pub fn mark_delete_on_reboot(path: &Path) {
        const MOVEFILE_DELAY_UNTIL_REBOOT: u32 = 0x0000_0004;
        let w = to_wide(&path.to_string_lossy());
        unsafe {
            let _ = MoveFileExW(w.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT);
        }
    }

    /// Remove unlocked entries bottom-up and register remaining locked files/dirs with `MOVEFILE_DELAY_UNTIL_REBOOT`.
    /// When `keep_marker` is `Some(marker)`, `marker` stays on disk and is queued for reboot deletion alongside the folder
    /// only if any sibling entry remains locked, preserving SFX ownership across pre-reboot re-runs.
    pub fn schedule_dir_delete_on_reboot(dir: &Path, remove_empty_parent: bool, keep_marker: Option<&Path>) {
        fn walk_bottom_up(cur: &Path, keep_marker: Option<&Path>) -> bool {
            let mut deferred = false;
            if is_real_dir(cur) {
                if let Ok(entries) = fs::read_dir(cur) {
                    for ent in entries.flatten() {
                        let p = ent.path();
                        if is_reparse_point(&p) {
                            if fs::remove_dir(&p).is_err() && fs::remove_file(&p).is_err() {
                                mark_delete_on_reboot(&p);
                                deferred = true;
                            }
                            continue;
                        }
                        clear_readonly_if_exists(&p);
                        if keep_marker == Some(p.as_path()) {
                            continue;
                        }
                        if is_real_dir(&p) {
                            if walk_bottom_up(&p, None) {
                                deferred = true;
                            }
                        } else if fs::remove_file(&p).is_err() {
                            mark_delete_on_reboot(&p);
                            deferred = true;
                        }
                    }
                }
            }
            if let Some(marker) = keep_marker {
                if marker.exists() {
                    if deferred || fs::remove_file(marker).is_err() {
                        mark_delete_on_reboot(marker);
                        deferred = true;
                    }
                }
            }
            if fs::remove_dir(cur).is_err() {
                mark_delete_on_reboot(cur);
                deferred = true;
            }
            deferred
        }

        if is_real_dir(dir) {
            let _ = walk_bottom_up(dir, keep_marker);
        }

        if remove_empty_parent {
            if let Some(parent) = dir.parent() {
                if !is_protected_parent_dir(parent) && dir_only_contains_child(parent, dir) {
                    if fs::remove_dir(parent).is_err() {
                        mark_delete_on_reboot(parent);
                    }
                    if let Some(gp) = nvidia_root_grandparent(parent) {
                        if !is_protected_parent_dir(gp) && dir_only_contains_child(gp, parent) && fs::remove_dir(gp).is_err() {
                            mark_delete_on_reboot(gp);
                        }
                    }
                }
            }
        }
    }
}

/// Shared Win32 window, GDI, DWM, and registry FFI helpers used by `setup_rust`.
pub mod win_api {
    use std::ffi::c_void;

    use crate::win_types::{to_wide, HANDLE, HCURSOR, HDC, HFONT, HGDIOBJ, HICON, HINSTANCE, HWND, MSG, PAINTSTRUCT, POINT, RECT, WNDCLASSEXW};

    #[link(name = "user32")]
    extern "system" {
        pub fn LoadIconW(hInstance: HINSTANCE, lpIconName: *const u16) -> HICON;
        pub fn LoadCursorW(hInstance: HINSTANCE, lpCursorName: *const u16) -> HCURSOR;
        pub fn SetCursor(hCursor: HCURSOR) -> HCURSOR;
        pub fn RegisterClassExW(lpWndClass: *const WNDCLASSEXW) -> u16;
        pub fn CreateWindowExW(
            dwExStyle: u32, lpClassName: *const u16, lpWindowName: *const u16, dwStyle: u32,
            X: i32, Y: i32, nWidth: i32, nHeight: i32,
            hWndParent: HWND, hMenu: *mut c_void, hInstance: HINSTANCE, lpParam: *mut c_void,
        ) -> HWND;
        pub fn ShowWindow(hWnd: HWND, nCmdShow: i32) -> i32;
        pub fn IsIconic(hWnd: HWND) -> i32;
        pub fn UpdateWindow(hWnd: HWND) -> i32;
        pub fn DestroyWindow(hWnd: HWND) -> i32;
        pub fn PostQuitMessage(nExitCode: i32);
        pub fn DefWindowProcW(hWnd: HWND, Msg: u32, wParam: usize, lParam: isize) -> isize;
        pub fn GetMessageW(lpMsg: *mut MSG, hWnd: HWND, wMsgFilterMin: u32, wMsgFilterMax: u32) -> i32;
        pub fn TranslateMessage(lpMsg: *const MSG) -> i32;
        pub fn DispatchMessageW(lpMsg: *const MSG) -> isize;
        pub fn BeginPaint(hWnd: HWND, lpPaint: *mut PAINTSTRUCT) -> HDC;
        pub fn EndPaint(hWnd: HWND, lpPaint: *const PAINTSTRUCT) -> i32;
        pub fn GetClientRect(hWnd: HWND, lpRect: *mut RECT) -> i32;
        pub fn ScreenToClient(hWnd: HWND, lpPoint: *mut POINT) -> i32;
        pub fn InvalidateRect(hWnd: HWND, lpRect: *const RECT, bErase: i32) -> i32;
        pub fn SetWindowPos(hWnd: HWND, hWndInsertAfter: HWND, X: i32, Y: i32, cx: i32, cy: i32, uFlags: u32) -> i32;
        pub fn GetSystemMetrics(nIndex: i32) -> i32;
        pub fn SetTimer(hWnd: HWND, nIDEvent: usize, uElapse: u32, lpTimerFunc: *const c_void) -> usize;
        pub fn KillTimer(hWnd: HWND, nIDEvent: usize) -> i32;
        pub fn PostMessageW(hWnd: HWND, Msg: u32, wParam: usize, lParam: isize) -> i32;
        pub fn GetWindowLongPtrW(hWnd: HWND, nIndex: i32) -> isize;
        pub fn SetWindowLongPtrW(hWnd: HWND, nIndex: i32, dwNewLong: isize) -> isize;
        fn ExitWindowsEx(uFlags: u32, dwReason: u32) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        pub fn CreateCompatibleDC(hdc: HDC) -> HDC;
        pub fn DeleteDC(hdc: HDC) -> i32;
        pub fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
        pub fn DeleteObject(ho: HGDIOBJ) -> i32;
        pub fn SetBkMode(hdc: HDC, mode: i32) -> i32;
        pub fn CreateFontW(
            cHeight: i32, cWidth: i32, cEscapement: i32, cOrientation: i32, cWeight: i32,
            bItalic: u32, bUnderline: u32, bStrikeOut: u32, iCharSet: u32, iOutPrecision: u32,
            iClipPrecision: u32, iQuality: u32, iPitchAndFamily: u32, pszFaceName: *const u16,
        ) -> HFONT;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetModuleHandleW(lpModuleName: *const u16) -> HINSTANCE;
        fn GetCurrentProcess() -> HANDLE;
        fn CloseHandle(hObject: HANDLE) -> i32;
        fn GetLastError() -> u32;
        fn SetLastError(dwErrCode: u32);
    }

    #[link(name = "dwmapi")]
    extern "system" {
        pub fn DwmSetWindowAttribute(hwnd: HWND, dwAttribute: u32, pvAttribute: *const c_void, cbAttribute: u32) -> i32;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn OpenProcessToken(ProcessHandle: HANDLE, DesiredAccess: u32, TokenHandle: *mut HANDLE) -> i32;
        fn LookupPrivilegeValueW(lpSystemName: *const u16, lpName: *const u16, lpLuid: *mut u64) -> i32;
        fn AdjustTokenPrivileges(
            TokenHandle: HANDLE,
            DisableAllPrivileges: i32,
            NewState: *const c_void,
            BufferLength: u32,
            PreviousState: *mut c_void,
            ReturnLength: *mut u32,
        ) -> i32;
        fn InitiateSystemShutdownExW(
            lpMachineName: *const u16,
            lpMessage: *const u16,
            dwTimeout: u32,
            bForceAppsClosed: i32,
            bRebootAfterShutdown: i32,
            dwReason: u32,
        ) -> i32;
    }

    /// Enable `SeShutdownPrivilege` and initiate a clean Windows reboot (`InitiateSystemShutdownExW` with `ExitWindowsEx` fallback).
    pub fn reboot_system_now_detailed() -> Result<(), String> {
        const TOKEN_ADJUST_PRIVILEGES: u32 = 0x0020;
        const TOKEN_QUERY: u32 = 0x0008;
        const SE_PRIVILEGE_ENABLED: u32 = 0x0000_0002;
        const EWX_REBOOT: u32 = 0x0000_0002;
        const EWX_FORCEIFHUNG: u32 = 0x0000_0010;
        const ERROR_SHUTDOWN_IN_PROGRESS: u32 = 1115;
        // SHTDN_REASON_FLAG_PLANNED | SHTDN_REASON_MAJOR_SOFTWARE | SHTDN_REASON_MINOR_INSTALLATION
        const SHTDN_REASON: u32 = 0x8002_0004;

        #[repr(C)]
        struct LuidAndAttributes {
            luid: u64,
            attributes: u32,
        }
        #[repr(C)]
        struct TokenPrivileges {
            privilege_count: u32,
            privileges: [LuidAndAttributes; 1],
        }

        unsafe {
            let mut priv_err: Option<String> = None;
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token) != 0 {
                let mut luid = 0u64;
                let name = to_wide("SeShutdownPrivilege");
                if LookupPrivilegeValueW(std::ptr::null(), name.as_ptr(), &mut luid) != 0 {
                    let tp = TokenPrivileges {
                        privilege_count: 1,
                        privileges: [LuidAndAttributes {
                            luid,
                            attributes: SE_PRIVILEGE_ENABLED,
                        }],
                    };
                    SetLastError(0);
                    let adj_ok = AdjustTokenPrivileges(
                        token,
                        0,
                        &tp as *const _ as *const c_void,
                        0,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                    );
                    let adj_err = GetLastError();
                    if adj_ok == 0 || adj_err != 0 {
                        priv_err = Some(format!("AdjustTokenPrivileges ok={adj_ok} err={adj_err}"));
                    }
                } else {
                    priv_err = Some(format!("LookupPrivilegeValueW err={}", GetLastError()));
                }
                CloseHandle(token);
            } else {
                priv_err = Some(format!("OpenProcessToken err={}", GetLastError()));
            }

            SetLastError(0);
            if InitiateSystemShutdownExW(
                std::ptr::null(),
                std::ptr::null(),
                0,
                0,
                1,
                SHTDN_REASON,
            ) != 0
            {
                return Ok(());
            }
            let init_err = GetLastError();
            if init_err == ERROR_SHUTDOWN_IN_PROGRESS {
                return Ok(());
            }

            SetLastError(0);
            if ExitWindowsEx(EWX_REBOOT | EWX_FORCEIFHUNG, SHTDN_REASON) != 0 {
                return Ok(());
            }
            let ewx_err = GetLastError();
            if ewx_err == ERROR_SHUTDOWN_IN_PROGRESS {
                return Ok(());
            }

            let priv_note = priv_err.unwrap_or_else(|| "SeShutdownPrivilege=ok".to_string());
            Err(format!(
                "{priv_note}; InitiateSystemShutdownExW err={init_err}; ExitWindowsEx(EWX_FORCEIFHUNG) err={ewx_err}"
            ))
        }
    }

    /// Enable `SeShutdownPrivilege` and initiate a clean Windows reboot.
    pub fn reboot_system_now() -> bool {
        reboot_system_now_detailed().is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::cli::parse_cli_args;
    use super::gdi_shared::clamp_dpi_for_canvas;
    use super::retry::retry_io;
    use super::win_types::{OwnedHandle, HANDLE, RECT};
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn silent_flag_matches_all_supported_variants() {
        assert!(parse_cli_args(&["-silent".to_string()], false).silent);
        assert!(parse_cli_args(&["/S".to_string()], false).silent);
        assert!(parse_cli_args(&["--silent".to_string()], false).silent);
        assert!(parse_cli_args(&["/q".to_string()], false).silent);
        assert!(!parse_cli_args(&["--uninstall".to_string()], false).silent);
    }

    #[test]
    fn clamp_dpi_bounds_canvas_safely_on_small_displays() {
        let small = RECT { left: 0, top: 0, right: 800, bottom: 600 };
        let clamped = clamp_dpi_for_canvas(192, small, 900, 580, 68);
        assert!(clamped >= 68 && clamped < 192);
    }

    #[test]
    fn retry_io_recovers_from_transient_sharing_violation() {
        let attempts = AtomicUsize::new(0);
        let res = retry_io(|| {
            if attempts.fetch_add(1, Ordering::SeqCst) < 2 {
                Err(io::Error::from_raw_os_error(32))
            } else {
                Ok(42)
            }
        })
        .unwrap();
        assert_eq!(res, 42);
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn owned_handle_rejects_null_and_invalid_handle_value() {
        assert!(OwnedHandle::new(std::ptr::null_mut()).is_none());
        assert!(OwnedHandle::new(-1isize as HANDLE).is_none());
    }

    #[test]
    fn cli_parser_validates_known_and_unknown_flags() {
        let ok = crate::cli::parse_cli_args(
            &[
                "--silent".into(),
                "--clean".into(),
                "--lang".into(),
                "en".into(),
                "--no-physx".into(),
                "--no-nvpi".into(),
                "--dry-run".into(),
                "--package-dir".into(),
                r"C:\Temp\pkg".into(),
                "--log-file=C:\\Temp\\my.log".into(),
                "--report-json".into(),
                r"C:\Temp\rep.json".into(),
                "--validate-package".into(),
                "--verify".into(),
            ],
            true,
        );
        assert!(ok.silent && ok.clean && ok.no_physx && ok.no_nvpi && ok.dry_run && ok.validate_package && ok.verify);
        assert_eq!(ok.package_dir.as_deref(), Some(std::path::Path::new(r"C:\Temp\pkg")));
        assert_eq!(ok.log_file.as_deref(), Some(std::path::Path::new(r"C:\Temp\my.log")));
        assert_eq!(ok.report_json.as_deref(), Some(std::path::Path::new(r"C:\Temp\rep.json")));
        assert_eq!(ok.lang_is_ru, Some(false));
        assert!(ok.unknown.is_empty());

        let setup_reject = crate::cli::parse_cli_args(
            &["--verify".into(), "--bogus-flag".into(), "--lang=de".into(), "--package-dir".into()],
            false,
        );
        assert_eq!(setup_reject.lang_is_ru, None);
        assert_eq!(setup_reject.unknown, vec!["--verify", "--bogus-flag", "--lang=de", "--package-dir"]);

        let slash_wu = crate::cli::parse_cli_args(&["/allow-wu-drivers".into()], false);
        assert!(slash_wu.allow_wu_drivers);
        assert!(slash_wu.unknown.is_empty());

        let eac = crate::cli::parse_cli_args(&["--eac-compat".into()], false);
        assert!(eac.eac_compat);
        assert!(eac.unknown.is_empty());
        let slash_eac = crate::cli::parse_cli_args(&["/eac-compat".into()], true);
        assert!(slash_eac.eac_compat);
        assert!(slash_eac.unknown.is_empty());
    }

    #[test]
    fn cli_conflict_and_path_resolution_work_consistently() {
        for bad in [
            vec!["--clean".to_string(), "--uninstall".to_string()],
            vec!["--no-clean".to_string(), "--uninstall".to_string()],
            vec!["--clean".to_string(), "--no-clean".to_string()],
            vec!["--clean".to_string(), "--upgrade".to_string()],
            vec!["--verify-installed".to_string(), "--uninstall".to_string()],
            vec!["--nvpi".to_string(), "--no-nvpi".to_string()],
            vec!["--validate-package".to_string(), "--dry-run".to_string()],
            vec!["--eac-compat".to_string(), "--silent".to_string()],
            vec!["--eac-compat".to_string(), "--uninstall".to_string()],
            vec!["--eac-compat".to_string(), "--verify".to_string()],
            vec!["--eac-compat".to_string(), "--validate-package".to_string()],
            vec!["--eac-compat".to_string(), "--verify-installed".to_string()],
        ] {
            let cli = crate::cli::parse_cli_args(&bad, true);
            assert!(crate::cli::cli_has_conflict(&cli), "expected conflict for {bad:?}");
        }
        let ok = crate::cli::parse_cli_args(&["--silent".into(), "--clean".into(), "--nvpi".into()], true);
        assert!(!crate::cli::cli_has_conflict(&ok));
        let upg = crate::cli::parse_cli_args(&["--silent".into(), "--no-clean".into()], true);
        assert!(upg.no_clean && !upg.clean && upg.unknown.is_empty());
        assert!(!crate::cli::cli_has_conflict(&upg));
        let upg2 = crate::cli::parse_cli_args(&["--upgrade".into()], false);
        assert!(upg2.no_clean && upg2.unknown.is_empty());

        let base = std::path::Path::new(r"C:\CallerWork");
        let resolved = crate::cli::resolve_forwarded_cli_paths(
            &[
                "--silent".into(),
                "--log-file".into(),
                "logs\\install.log".into(),
                "--report-json=out.json".into(),
                "--package-dir".into(),
                "pkg_sub".into(),
                "/log-file:C:\\Abs\\keep.log".into(),
            ],
            base,
        );
        assert_eq!(
            resolved,
            vec![
                "--silent",
                "--log-file",
                r"C:\CallerWork\logs\install.log",
                r"--report-json=C:\CallerWork\out.json",
                "--package-dir",
                r"C:\CallerWork\pkg_sub",
                r"/log-file:C:\Abs\keep.log",
            ]
        );

        let bom_utf16 = [0xFFu8, 0xFE, b'O', 0, b'K', 0];
        assert_eq!(crate::text::decode_utf16le_or_utf8(&bom_utf16), "OK");
        let no_bom_utf16 = [b'[', 0, b'V', 0, b'e', 0, b'r', 0, b']', 0];
        assert_eq!(crate::text::decode_utf16le_or_utf8(&no_bom_utf16), "[Ver]");
        assert_eq!(crate::text::strip_inf_comment(r#"VAL = "Foo;Bar" ; trailing comment"#), r#"VAL = "Foo;Bar""#);
        assert_eq!(
            crate::text::parse_exe_path_from_cmd(r#""D:\NVIDIA\uninst.exe" --silent"#),
            Some(std::path::PathBuf::from(r"D:\NVIDIA\uninst.exe"))
        );
        assert_eq!(
            crate::text::parse_exe_path_from_cmd(r"C:\Program Files\VulkanRT\UninstallVulkanRT.exe /S"),
            Some(std::path::PathBuf::from(r"C:\Program Files\VulkanRT\UninstallVulkanRT.exe"))
        );
        assert_eq!(crate::text::parse_exe_path_from_cmd("   "), None);
    }

    #[test]
    fn fs_win_safe_remove_clears_readonly_without_error() {
        let dir = std::env::temp_dir().join(format!("ofd_fswin_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("nested");
        std::fs::create_dir_all(&sub).unwrap();
        let ro_file = sub.join("readonly.txt");
        std::fs::write(&ro_file, b"ro").unwrap();
        let mut perms = std::fs::metadata(&ro_file).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ro_file, perms).unwrap();

        super::fs_win::remove_dir_all_clearing_readonly(&dir).unwrap();
        assert!(!dir.exists(), "ReadOnly tree must be removed cleanly");
    }

    #[test]
    fn schedule_dir_delete_spares_protected_temp_parent() {
        let base = std::env::temp_dir().join(format!("ofd_prot_parent_{}", std::process::id()));
        let fake_temp = base.join("Temp");
        let work = fake_temp.join("unpack_62147");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&work).unwrap();
        let marker = work.join(".ofd_sfx_unpack");
        std::fs::write(&marker, b"1").unwrap();
        std::fs::write(work.join("payload.bin"), b"data").unwrap();

        super::fs_win::schedule_dir_delete_on_reboot(&work, true, Some(&marker));
        assert!(!work.exists(), "unlocked unpack directory should be cleaned up immediately");
        assert!(fake_temp.is_dir(), "protected Temp parent directory must NEVER be deleted");
        let _ = std::fs::remove_dir_all(&base);
    }
}
