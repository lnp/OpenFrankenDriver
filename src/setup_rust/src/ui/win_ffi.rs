#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;

pub(super) use crate::win32::to_wide;
pub(super) use ofd_core::gdi_shared::get_monitor_work_area;
pub(super) use ofd_core::win_types::*;

pub(super) const WS_POPUP: u32 = 0x8000_0000;
pub(super) const WS_MINIMIZEBOX: u32 = 0x0002_0000;
pub(super) const WS_VISIBLE: u32 = 0x1000_0000;
pub(super) const WS_EX_APPWINDOW: u32 = 0x0004_0000;
pub(super) const WS_BORDERLESS_SQUARE: u32 = WS_POPUP | WS_MINIMIZEBOX | WS_VISIBLE;

pub(super) const WM_CREATE: u32 = 0x0001;
pub(super) const WM_DESTROY: u32 = 0x0002;
pub(super) const WM_SIZE: u32 = 0x0005;
pub(super) const WM_PAINT: u32 = 0x000F;
pub(super) const WM_CLOSE: u32 = 0x0010;
pub(super) const WM_ERASEBKGND: u32 = 0x0014;
pub(super) const WM_SETTINGCHANGE: u32 = 0x001A;
pub(super) const WM_DISPLAYCHANGE: u32 = 0x007E;
pub(super) const WM_NCHITTEST: u32 = 0x0084;
pub(super) const WM_DPICHANGED: u32 = 0x02E0;
pub(super) const WM_KEYDOWN: u32 = 0x0100;
pub(super) const WM_TIMER: u32 = 0x0113;
pub(super) const WM_MOUSEMOVE: u32 = 0x0200;
pub(super) const WM_LBUTTONDOWN: u32 = 0x0201;
pub(super) const WM_LBUTTONUP: u32 = 0x0202;
pub(super) const WM_CAPTURECHANGED: u32 = 0x0215;
pub(super) const WM_SETCURSOR: u32 = 0x0020;
pub(super) const WM_APP_WORKER: u32 = 0x8001;

pub(super) const HTCLIENT: isize = 1;
pub(super) const HTCAPTION: isize = 2;

pub(super) const VK_LEFT: usize = 0x25;
pub(super) const VK_RIGHT: usize = 0x27;
pub(super) const VK_ESCAPE: usize = 0x1B;
pub(super) const VK_RETURN: usize = 0x0D;

pub(super) const TIMER_SLIDE: usize = 1;
pub(super) const TIMER_POLL: usize = 2;
pub(super) const TIMER_CRT: usize = 3;
pub(super) const TIMER_ANIM: usize = 4;

pub(super) const ETO_OPAQUE: u32 = 0x0002;

pub(super) const SW_SHOW: i32 = 5;
pub(super) const SW_MINIMIZE: i32 = 6;
pub(super) const PS_SOLID: i32 = 0;
pub(super) const TRANSPARENT: i32 = 1;
pub(super) const DEFAULT_CHARSET: u32 = 1;
pub(super) const CLEARTYPE_QUALITY: u32 = 5;
pub(super) const FW_NORMAL: i32 = 400;
pub(super) const FW_SEMIBOLD: i32 = 600;
pub(super) const FW_BOLD: i32 = 700;

pub(super) const DT_LEFT: u32 = 0x0000;
pub(super) const DT_CENTER: u32 = 0x0001;
pub(super) const DT_RIGHT: u32 = 0x0002;
pub(super) const DT_VCENTER: u32 = 0x0004;
pub(super) const DT_WORDBREAK: u32 = 0x0010;
pub(super) const DT_SINGLELINE: u32 = 0x0020;
pub(super) const DT_END_ELLIPSIS: u32 = 0x8000;
pub(super) const DT_PATH_ELLIPSIS: u32 = 0x4000;
pub(super) const DT_NOPREFIX: u32 = 0x0800;

pub(super) const SM_CXSCREEN: i32 = 0;
pub(super) const SM_CYSCREEN: i32 = 1;
pub(super) const IDC_ARROW: usize = 32512;
pub(super) const IDC_HAND: usize = 32649;
pub(super) const MB_OK: u32 = 0;
pub(super) const MB_ICONERROR: u32 = 0x10;

#[repr(C)]
pub(super) struct BitmapInfoHeader {
    pub(super) bi_size: u32,
    pub(super) bi_width: i32,
    pub(super) bi_height: i32,
    pub(super) bi_planes: u16,
    pub(super) bi_bit_count: u16,
    pub(super) bi_compression: u32,
    pub(super) bi_size_image: u32,
    pub(super) bi_x_pels: i32,
    pub(super) bi_y_pels: i32,
    pub(super) bi_clr_used: u32,
    pub(super) bi_clr_important: u32,
}

#[repr(C)]
pub(super) struct BitmapInfo {
    pub(super) bmi_header: BitmapInfoHeader,
    pub(super) bmi_colors: [u32; 3],
}

#[repr(C)]
pub(super) struct GdiplusStartupInput {
    pub(super) gdiplus_version: u32,
    pub(super) debug_event_callback: usize,
    pub(super) suppress_background_thread: i32,
    pub(super) suppress_external_codecs: i32,
}

extern "system" {
    pub(super) fn GetModuleHandleW(lpModuleName: *const u16) -> HINSTANCE;
    pub(super) fn LoadIconW(hInstance: HINSTANCE, lpIconName: *const u16) -> HICON;
    pub(super) fn LoadCursorW(hInstance: HINSTANCE, lpCursorName: *const u16) -> HCURSOR;
    pub(super) fn SetCursor(hCursor: HCURSOR) -> HCURSOR;
    pub(super) fn RegisterClassExW(lpWndClass: *const WNDCLASSEXW) -> u16;
    pub(super) fn AdjustWindowRectEx(lpRect: *mut RECT, dwStyle: u32, bMenu: i32, dwExStyle: u32) -> i32;
    pub(super) fn CreateWindowExW(
        dwExStyle: u32, lpClassName: *const u16, lpWindowName: *const u16, dwStyle: u32,
        X: i32, Y: i32, nWidth: i32, nHeight: i32,
        hWndParent: HWND, hMenu: *mut c_void, hInstance: HINSTANCE, lpParam: *mut c_void,
    ) -> HWND;
    pub(super) fn ShowWindow(hWnd: HWND, nCmdShow: i32) -> i32;
    pub(super) fn UpdateWindow(hWnd: HWND) -> i32;
    pub(super) fn DestroyWindow(hWnd: HWND) -> i32;
    pub(super) fn PostQuitMessage(nExitCode: i32);
    pub(super) fn DefWindowProcW(hWnd: HWND, Msg: u32, wParam: usize, lParam: isize) -> isize;
    pub(super) fn GetMessageW(lpMsg: *mut MSG, hWnd: HWND, wMsgFilterMin: u32, wMsgFilterMax: u32) -> i32;
    pub(super) fn TranslateMessage(lpMsg: *const MSG) -> i32;
    pub(super) fn DispatchMessageW(lpMsg: *const MSG) -> isize;
    pub(super) fn BeginPaint(hWnd: HWND, lpPaint: *mut PAINTSTRUCT) -> HDC;
    pub(super) fn EndPaint(hWnd: HWND, lpPaint: *const PAINTSTRUCT) -> i32;
    pub(super) fn GetClientRect(hWnd: HWND, lpRect: *mut RECT) -> i32;
    pub(super) fn ScreenToClient(hWnd: HWND, lpPoint: *mut POINT) -> i32;
    pub(super) fn GetCursorPos(lpPoint: *mut POINT) -> i32;
    pub(super) fn SetCapture(hWnd: HWND) -> HWND;
    pub(super) fn ReleaseCapture() -> i32;
    pub(super) fn ShellExecuteW(
        hwnd: HWND, lpOperation: *const u16, lpFile: *const u16,
        lpParameters: *const u16, lpDirectory: *const u16, nShowCmd: i32,
    ) -> *mut c_void;
    pub(super) fn InvalidateRect(hWnd: HWND, lpRect: *const RECT, bErase: i32) -> i32;
    pub(super) fn SetWindowPos(hWnd: HWND, hWndInsertAfter: HWND, X: i32, Y: i32, cx: i32, cy: i32, uFlags: u32) -> i32;
    pub(super) fn GetForegroundWindow() -> HWND;
    pub(super) fn SetForegroundWindow(hWnd: HWND) -> i32;
    pub(super) fn BringWindowToTop(hWnd: HWND) -> i32;
    pub(super) fn SetActiveWindow(hWnd: HWND) -> HWND;
    pub(super) fn SetFocus(hWnd: HWND) -> HWND;
    pub(super) fn GetWindowThreadProcessId(hWnd: HWND, lpdwProcessId: *mut u32) -> u32;
    pub(super) fn AttachThreadInput(idAttach: u32, idAttachTo: u32, fAttach: i32) -> i32;
    pub(super) fn GetCurrentThreadId() -> u32;
    pub(super) fn GetSystemMetrics(nIndex: i32) -> i32;
    pub(super) fn GetDpiForWindow(hwnd: HWND) -> u32;
    pub(super) fn SetTimer(hWnd: HWND, nIDEvent: usize, uElapse: u32, lpTimerFunc: *const c_void) -> usize;
    pub(super) fn KillTimer(hWnd: HWND, uIDEvent: usize) -> i32;
    pub(super) fn PostMessageW(hWnd: HWND, Msg: u32, wParam: usize, lParam: isize) -> i32;
    pub(super) fn GetWindowLongPtrW(hWnd: HWND, nIndex: i32) -> isize;
    pub(super) fn SetWindowLongPtrW(hWnd: HWND, nIndex: i32, dwNewLong: isize) -> isize;
    pub(super) fn MessageBoxW(hWnd: HWND, lpText: *const u16, lpCaption: *const u16, uType: u32) -> i32;

    pub(super) fn CreateCompatibleDC(hdc: HDC) -> HDC;
    pub(super) fn DeleteDC(hdc: HDC) -> i32;
    pub(super) fn CreateCompatibleBitmap(hdc: HDC, cx: i32, cy: i32) -> HBITMAP;
    pub(super) fn CreateDIBSection(
        hdc: HDC,
        pbmi: *const BitmapInfo,
        usage: u32,
        ppv_bits: *mut *mut c_void,
        h_section: *mut c_void,
        offset: u32,
    ) -> HBITMAP;
    pub(super) fn GdiFlush() -> i32;
    pub(super) fn SelectObject(hdc: HDC, h: HGDIOBJ) -> HGDIOBJ;
    pub(super) fn DeleteObject(ho: HGDIOBJ) -> i32;
    pub(super) fn BitBlt(hdc: HDC, x: i32, y: i32, cx: i32, cy: i32, hdcSrc: HDC, x1: i32, y1: i32, rop: u32) -> i32;
    pub(super) fn CreateSolidBrush(color: u32) -> HBRUSH;
    pub(super) fn CreatePen(iStyle: i32, cWidth: i32, color: u32) -> HPEN;
    pub(super) fn FillRect(hDC: HDC, lprc: *const RECT, hbr: HBRUSH) -> i32;
    pub(super) fn RoundRect(hdc: HDC, left: i32, top: i32, right: i32, bottom: i32, width: i32, height: i32) -> i32;
    pub(super) fn Ellipse(hdc: HDC, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    pub(super) fn MoveToEx(hdc: HDC, x: i32, y: i32, lppt: *mut POINT) -> i32;
    pub(super) fn LineTo(hdc: HDC, x: i32, y: i32) -> i32;
    pub(super) fn SetBkMode(hdc: HDC, mode: i32) -> i32;
    pub(super) fn SetBkColor(hdc: HDC, color: u32) -> u32;
    pub(super) fn SetTextColor(hdc: HDC, color: u32) -> u32;
    pub(super) fn ExtTextOutW(
        hdc: HDC, x: i32, y: i32, options: u32, lprc: *const RECT,
        lpString: *const u16, c: u32, lpDx: *const i32,
    ) -> i32;
    pub(super) fn SaveDC(hdc: HDC) -> i32;
    pub(super) fn RestoreDC(hdc: HDC, nSavedDC: i32) -> i32;
    pub(super) fn IntersectClipRect(hdc: HDC, left: i32, top: i32, right: i32, bottom: i32) -> i32;
    pub(super) fn CreateFontW(
        cHeight: i32, cWidth: i32, cEscapement: i32, cOrientation: i32, cWeight: i32,
        bItalic: u32, bUnderline: u32, bStrikeOut: u32, iCharSet: u32, iOutPrecision: u32,
        iClipPrecision: u32, iQuality: u32, iPitchAndFamily: u32, pszFaceName: *const u16,
    ) -> HFONT;
    pub(super) fn DrawTextW(hdc: HDC, lpchText: *const u16, cchText: i32, lprc: *mut RECT, format: u32) -> i32;
    pub(super) fn GetTextExtentPoint32W(hdc: HDC, lpString: *const u16, c: i32, psizl: *mut POINT) -> i32;

    pub(super) fn DwmSetWindowAttribute(hwnd: HWND, dwAttribute: u32, pvAttribute: *const c_void, cbAttribute: u32) -> i32;

    pub(super) fn SHCreateMemStream(pInit: *const u8, cbInit: u32) -> *mut c_void;
    pub(super) fn GdiplusStartup(token: *mut usize, input: *const GdiplusStartupInput, output: *mut c_void) -> i32;
    pub(super) fn GdiplusShutdown(token: usize);
    pub(super) fn GdipCreateFromHDC(hdc: HDC, graphics: *mut *mut c_void) -> i32;
    pub(super) fn GdipDeleteGraphics(graphics: *mut c_void) -> i32;
    pub(super) fn GdipSetInterpolationMode(graphics: *mut c_void, mode: i32) -> i32;
    pub(super) fn GdipLoadImageFromStream(stream: *mut c_void, image: *mut *mut c_void) -> i32;
    pub(super) fn GdipDisposeImage(image: *mut c_void) -> i32;
    pub(super) fn GdipGetImageWidth(image: *mut c_void, width: *mut u32) -> i32;
    pub(super) fn GdipGetImageHeight(image: *mut c_void, height: *mut u32) -> i32;
    pub(super) fn GdipDrawImageRectI(graphics: *mut c_void, image: *mut c_void, x: i32, y: i32, width: i32, height: i32) -> i32;
    pub(super) fn GdipDrawImageRectRectI(
        graphics: *mut c_void, image: *mut c_void,
        dstx: i32, dsty: i32, dstwidth: i32, dstheight: i32,
        srcx: i32, srcy: i32, srcwidth: i32, srcheight: i32,
        srcUnit: i32, imageAttributes: *const c_void, callback: *const c_void, callbackData: *const c_void,
    ) -> i32;
    pub(super) fn GdipCreateLineBrushI(
        point1: *const POINT, point2: *const POINT, color1: u32, color2: u32,
        wrapMode: i32, lineGradient: *mut *mut c_void,
    ) -> i32;
    pub(super) fn GdipFillRectangleI(graphics: *mut c_void, brush: *mut c_void, x: i32, y: i32, width: i32, height: i32) -> i32;
    pub(super) fn GdipDeleteBrush(brush: *mut c_void) -> i32;
    pub(super) fn GdipSetSmoothingMode(graphics: *mut c_void, smoothingMode: i32) -> i32;
    pub(super) fn GdipCreateSolidFill(color: u32, brush: *mut *mut c_void) -> i32;
    pub(super) fn GdipCreatePen1(color: u32, width: f32, unit: i32, pen: *mut *mut c_void) -> i32;
    pub(super) fn GdipSetPenStartCap(pen: *mut c_void, startCap: i32) -> i32;
    pub(super) fn GdipSetPenEndCap(pen: *mut c_void, endCap: i32) -> i32;
    pub(super) fn GdipSetPenLineJoin(pen: *mut c_void, lineJoin: i32) -> i32;
    pub(super) fn GdipDeletePen(pen: *mut c_void) -> i32;
    pub(super) fn GdipFillEllipse(graphics: *mut c_void, brush: *mut c_void, x: f32, y: f32, width: f32, height: f32) -> i32;
    pub(super) fn GdipDrawEllipse(graphics: *mut c_void, pen: *mut c_void, x: f32, y: f32, width: f32, height: f32) -> i32;
    pub(super) fn GdipFillPolygon(graphics: *mut c_void, brush: *mut c_void, points: *const POINTF, count: i32, fillMode: i32) -> i32;
    pub(super) fn GdipDrawPolygon(graphics: *mut c_void, pen: *mut c_void, points: *const POINTF, count: i32) -> i32;
    pub(super) fn GdipDrawLine(graphics: *mut c_void, pen: *mut c_void, x1: f32, y1: f32, x2: f32, y2: f32) -> i32;
    pub(super) fn GdipDrawBezier(
        graphics: *mut c_void, pen: *mut c_void,
        x1: f32, y1: f32, x2: f32, y2: f32, x3: f32, y3: f32, x4: f32, y4: f32,
    ) -> i32;
}

pub(super) const COL_BG: u32 = rgb(22, 25, 29);
pub(super) const COL_SIDEBAR: u32 = rgb(22, 25, 29);
pub(super) const COL_CARD: u32 = rgb(28, 32, 38);
pub(super) const COL_CARD_HOVER: u32 = rgb(36, 42, 50);
pub(super) const COL_BORDER: u32 = rgb(46, 54, 63);
pub(super) const COL_OUTER_BORDER: u32 = rgb(56, 65, 75);
pub(super) const COL_GREEN: u32 = rgb(118, 185, 0);
pub(super) const COL_GREEN_HOVER: u32 = rgb(134, 206, 8);
pub(super) const COL_GREEN_DARK: u32 = rgb(62, 102, 0);
pub(super) const COL_AMBER: u32 = rgb(224, 159, 42);
pub(super) const COL_RED: u32 = rgb(166, 40, 44);
pub(super) const COL_RED_HOVER: u32 = rgb(198, 50, 55);
pub(super) const COL_TEXT: u32 = rgb(244, 246, 248);
pub(super) const COL_MUTED: u32 = rgb(146, 156, 166);
pub(super) const COL_DARK_TXT: u32 = rgb(14, 18, 12);
pub(super) const COL_CRT_BG: u32 = rgb(8, 12, 10);
pub(super) const COL_CRT_BORDER: u32 = rgb(28, 42, 32);
pub(super) const COL_CRT_PH: u32 = rgb(110, 225, 130);
pub(super) const COL_CRT_DIM: u32 = rgb(58, 122, 72);

