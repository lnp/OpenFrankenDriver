//! Shared primitives for `open_franken_setup` and `open_franken_sfx`:
//! IPC contracts, CLI flags, EN/RU localization, Win32 FFI structs, logging, GDI helpers, and AV lock retry.

#![allow(non_camel_case_types, non_snake_case, clippy::upper_case_acronyms)]

pub mod constants {
    pub const SETUP_MUTEX: &str = r"Local\OpenFrankenDriver_SetupMutex";
    pub const SFX_MUTEX: &str = r"Local\OpenFrankenDriver_SFXMutex";
    pub const SFX_UNPACK_MARKER: &str = ".ofd_sfx_unpack";
    pub const ARP_KEY_PATH: &str = r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\OpenFrankenDriver";
    pub const OFD_MAGIC_START: &[u8] = b";!@OFD@!1";
    pub const OFD_MAGIC_END: &[u8] = b";!@OFD_END@!";

    pub fn has_silent_flag(args: &[String]) -> bool {
        crate::cli::parse_cli_args(args, false).silent
    }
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
        pub nvpi: bool,
        pub no_nvpi: bool,
        pub allow_wu_drivers: bool,
        pub no_physx: bool,
        pub no_hdaudio: bool,
        pub no_nvcpl: bool,
        pub no_vcpp: bool,
        pub dry_run: bool,
        pub validate_package: bool,
        pub verify_installed: bool,
        pub help: bool,
        pub version: bool,
        pub verify: bool,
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
                    if next.starts_with("en") || next.starts_with("ru") {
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
                if !val.starts_with("en") && !val.starts_with("ru") {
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
                "--nvpi" | "-nvpi" | "/nvpi" => out.nvpi = true,
                "--no-nvpi" | "/no-nvpi" => out.no_nvpi = true,
                "--no-wu-block" | "--allow-wu-drivers" | "/no-wu-block" => out.allow_wu_drivers = true,
                "--no-physx" | "/no-physx" => out.no_physx = true,
                "--no-hdaudio" | "/no-hdaudio" => out.no_hdaudio = true,
                "--no-nvcpl" | "/no-nvcpl" => out.no_nvcpl = true,
                "--no-vcpp" | "/no-vcpp" => out.no_vcpp = true,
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
}

pub mod i18n {
    use std::sync::atomic::{AtomicBool, Ordering};

    static LANG_IS_RU: AtomicBool = AtomicBool::new(true);

    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }

    /// Detect Russian UI language (primary LANG_RUSSIAN = 0x19) or apply explicit `--lang=en|ru` (last match wins).
    pub fn init_from_args(args: &[String]) {
        let mut explicit: Option<bool> = None;
        let mut i = 0usize;
        while i < args.len() {
            let low = args[i].trim().to_ascii_lowercase();
            if let Some(val) = low
                .strip_prefix("--lang=")
                .or_else(|| low.strip_prefix("-lang="))
                .or_else(|| low.strip_prefix("/lang="))
                .or_else(|| low.strip_prefix("--lang:"))
                .or_else(|| low.strip_prefix("-lang:"))
                .or_else(|| low.strip_prefix("/lang:"))
            {
                if val.starts_with("en") {
                    explicit = Some(false);
                } else if val.starts_with("ru") {
                    explicit = Some(true);
                }
            } else if (low == "--lang" || low == "-lang" || low == "/lang") && i + 1 < args.len() {
                let next = args[i + 1].trim().to_ascii_lowercase();
                if next.starts_with("en") {
                    explicit = Some(false);
                    i += 1;
                } else if next.starts_with("ru") {
                    explicit = Some(true);
                    i += 1;
                }
            }
            i += 1;
        }
        if let Some(is_ru) = explicit {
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

        #[inline]
        pub fn as_raw(&self) -> HANDLE {
            self.0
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

    use crate::win_types::{to_wide, HDC, HFONT, HGDIOBJ, HPEN, HWND, MONITORINFO, POINT, RECT};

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
    }

    pub unsafe fn fill_rect_opaque(hdc: HDC, rc: RECT, color: u32) {
        SetBkColor(hdc, color);
        ExtTextOutW(hdc, 0, 0, 0x0002 /* ETO_OPAQUE */, &rc, std::ptr::null(), 0, std::ptr::null());
    }

    pub unsafe fn draw_frame_rect(hdc: HDC, rc: RECT, color: u32) {
        let pen = CreatePen(0 /* PS_SOLID */, 1, color);
        let old_p = SelectObject(hdc, pen as HGDIOBJ);
        MoveToEx(hdc, rc.left, rc.top, std::ptr::null_mut());
        LineTo(hdc, rc.right - 1, rc.top);
        LineTo(hdc, rc.right - 1, rc.bottom - 1);
        LineTo(hdc, rc.left, rc.bottom - 1);
        LineTo(hdc, rc.left, rc.top);
        SelectObject(hdc, old_p);
        DeleteObject(pen as HGDIOBJ);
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
    use std::sync::{Mutex, OnceLock};

    use crate::retry::retry_io;
    use crate::win_types::{from_wide, to_wide, HANDLE, HWND};

    const CSIDL_COMMON_APPDATA: i32 = 0x0023;
    const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024;
    static LOG_LOCK: Mutex<()> = Mutex::new(());
    static LIVE_LOG: Mutex<String> = Mutex::new(String::new());
    static LOG_PATH_CACHE: OnceLock<PathBuf> = OnceLock::new();

    extern "system" {
        fn SHGetFolderPathW(hwnd: HWND, csidl: i32, hToken: HANDLE, dwFlags: u32, pszPath: *mut u16) -> i32;
        fn CreateMutexW(lpMutexAttributes: *const std::ffi::c_void, bInitialOwner: i32, lpName: *const u16) -> HANDLE;
        fn CloseHandle(hObject: HANDLE) -> i32;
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
        let _ = LOG_PATH_CACHE.set(p);
    }

    pub fn log_file_path() -> PathBuf {
        LOG_PATH_CACHE
            .get_or_init(|| {
                let dir = program_data_dir().join("OpenFrankenDriver");
                if fs::create_dir_all(&dir).is_ok() {
                    dir.join("setup.log")
                } else {
                    std::env::temp_dir().join("OpenFrankenDriver_setup.log")
                }
            })
            .clone()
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

    pub fn acquire_single_instance_mutex(name: &str) -> Result<HANDLE, ()> {
        let w = to_wide(name);
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, w.as_ptr());
            if h.is_null() {
                return Err(());
            }
            if GetLastError() == 183 /* ERROR_ALREADY_EXISTS */ {
                CloseHandle(h);
                return Err(());
            }
            Ok(h)
        }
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

#[cfg(test)]
mod tests {
    use super::constants::has_silent_flag;
    use super::gdi_shared::clamp_dpi_for_canvas;
    use super::retry::retry_io;
    use super::win_types::{OwnedHandle, HANDLE, RECT};
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn silent_flag_matches_all_supported_variants() {
        assert!(has_silent_flag(&["-silent".to_string()]));
        assert!(has_silent_flag(&["/S".to_string()]));
        assert!(has_silent_flag(&["--silent".to_string()]));
        assert!(has_silent_flag(&["/q".to_string()]));
        assert!(!has_silent_flag(&["--uninstall".to_string()]));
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
        assert!(ok.unknown.is_empty());

        let setup_reject = crate::cli::parse_cli_args(
            &["--verify".into(), "--bogus-flag".into(), "--lang=de".into(), "--package-dir".into()],
            false,
        );
        assert_eq!(setup_reject.unknown, vec!["--verify", "--bogus-flag", "--lang=de", "--package-dir"]);
    }
}
