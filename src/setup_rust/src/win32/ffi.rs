#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::c_void;

pub type HKEY = *mut c_void;
pub type HWND = *mut c_void;
pub type HANDLE = *mut c_void;
pub type SC_HANDLE = *mut c_void;

pub const HKEY_CLASSES_ROOT: HKEY = 0x8000_0000usize as HKEY;
pub const HKEY_CURRENT_USER: HKEY = 0x8000_0001usize as HKEY;
pub const HKEY_LOCAL_MACHINE: HKEY = 0x8000_0002usize as HKEY;

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;
pub(super) const CREATE_SUSPENDED: u32 = 0x0000_0004;

pub(super) const ERROR_SUCCESS: i32 = 0;
pub(super) const ERROR_FILE_NOT_FOUND: i32 = 2;
pub(super) const ERROR_MORE_DATA: i32 = 234;
pub(super) const ERROR_NO_MORE_ITEMS: i32 = 259;
pub(super) const MOVEFILE_DELAY_UNTIL_REBOOT: u32 = 0x0000_0004;

pub(super) const KEY_QUERY_VALUE: u32 = 0x0001;
pub(super) const KEY_SET_VALUE: u32 = 0x0002;
pub(super) const KEY_ENUMERATE_SUB_KEYS: u32 = 0x0008;
pub(super) const DELETE: u32 = 0x0001_0000;
pub(super) const KEY_READ: u32 = 0x20019;
pub(super) const KEY_WRITE: u32 = 0x20006;
pub(super) const KEY_WOW64_64KEY: u32 = 0x0100;
pub(super) const KEY_WOW64_32KEY: u32 = 0x0200;

pub(super) const REG_SZ: u32 = 1;
pub(super) const REG_EXPAND_SZ: u32 = 2;
pub(super) const REG_DWORD: u32 = 4;
pub(super) const REG_MULTI_SZ: u32 = 7;

pub(super) const SC_MANAGER_CONNECT: u32 = 0x0001;
pub(super) const SERVICE_START: u32 = 0x0010;
pub(super) const SERVICE_STOP: u32 = 0x0020;
pub(super) const SERVICE_QUERY_STATUS: u32 = 0x0004;
pub(super) const SERVICE_CONTROL_STOP: u32 = 0x0000_0001;
pub(super) const SERVICE_STOPPED: u32 = 0x0000_0001;
pub(super) const SERVICE_STOP_PENDING: u32 = 0x0000_0003;
pub(super) const SERVICE_RUNNING: u32 = 0x0000_0004;
pub(super) const ERROR_SERVICE_ALREADY_RUNNING: u32 = 1056;
pub(super) const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;
pub(super) const ERROR_SERVICE_CANNOT_ACCEPT_CTRL: u32 = 1061;
pub(super) const ERROR_SERVICE_MARKED_FOR_DELETE: u32 = 1072;
pub(super) const SC_STATUS_PROCESS_INFO: u32 = 0;

pub(super) const DIGCF_PRESENT: u32 = 0x0000_0002;
pub(super) const DIGCF_ALLCLASSES: u32 = 0x0000_0004;
pub(super) const SPDRP_DEVICEDESC: u32 = 0x0000_0000;
pub(super) const SPDRP_HARDWAREID: u32 = 0x0000_0001;
pub(super) const SPDRP_COMPATIBLEIDS: u32 = 0x0000_0002;
pub(super) const SPDRP_CLASS: u32 = 0x0000_0007;
pub(super) const SPDRP_DRIVER: u32 = 0x0000_0009;
pub(super) const DIF_REMOVE: u32 = 0x0000_0005;
pub(super) const DIF_PROPERTYCHANGE: u32 = 0x0000_0012;
pub(super) const DICS_PROPCHANGE: u32 = 0x0000_0003;
pub(super) const DICS_FLAG_GLOBAL: u32 = 0x0000_0001;
pub(super) const DI_REMOVEDEVICE_GLOBAL: u32 = 0x0000_0001;
pub(super) const CR_NO_SUCH_DEVNODE: u32 = 0x0000_000D;

pub(super) const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
pub(super) const PROCESS_TERMINATE: u32 = 0x0001;
pub(super) const SYNCHRONIZE: u32 = 0x0010_0000;

pub(super) const HWND_BROADCAST: HWND = 0xFFFFusize as HWND;
pub(super) const WM_SETTINGCHANGE: u32 = 0x001A;
pub(super) const SMTO_ABORTIFHUNG: u32 = 0x0002;

pub const CSIDL_DESKTOPDIRECTORY: i32 = 0x0010;
pub const CSIDL_COMMON_PROGRAMS: i32 = 0x0017;
pub const CSIDL_COMMON_DESKTOPDIRECTORY: i32 = 0x0019;
pub const CSIDL_PROGRAMS: i32 = 0x0002;
pub const CSIDL_APPDATA: i32 = 0x001A;
pub const CSIDL_LOCAL_APPDATA: i32 = 0x001C;

pub(super) const SHCNE_CREATE: i32 = 0x0000_0002;
pub(super) const SHCNE_DELETE: i32 = 0x0000_0004;
pub(super) const SHCNE_UPDATEDIR: i32 = 0x0000_1000;
pub(super) const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
pub(super) const SHCNF_PATHW: u32 = 0x0005;
pub(super) const SHCNF_IDLIST: u32 = 0x0000;
pub(super) const SHCNF_FLUSHNOWAIT: u32 = 0x2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegView {
    Native64,
    Wow32,
}

impl RegView {
    pub(super) fn sam(self) -> u32 {
        match self {
            RegView::Native64 => KEY_WOW64_64KEY,
            RegView::Wow32 => KEY_WOW64_32KEY,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct GUID {
    pub data1: u32,
    pub data2: u16,
    pub data3: u16,
    pub data4: [u8; 8],
}

#[repr(C)]
pub(super) struct SP_DEVINFO_DATA {
    pub cb_size: u32,
    pub class_guid: GUID,
    pub dev_inst: u32,
    pub reserved: usize,
}

#[repr(C)]
pub(super) struct SP_CLASSINSTALL_HEADER {
    pub cb_size: u32,
    pub install_function: u32,
}

#[repr(C)]
pub(super) struct SP_PROPCHANGE_PARAMS {
    pub class_install_header: SP_CLASSINSTALL_HEADER,
    pub state_change: u32,
    pub scope: u32,
    pub hw_profile: u32,
}

#[repr(C)]
pub(super) struct SP_REMOVEDEVICE_PARAMS {
    pub class_install_header: SP_CLASSINSTALL_HEADER,
    pub scope: u32,
    pub hw_profile: u32,
}

pub(super) const DI_NEEDRESTART: u32 = 0x0000_0080;
pub(super) const DI_NEEDREBOOT: u32 = 0x0000_0100;

#[repr(C)]
pub(super) struct SP_DEVINSTALL_PARAMS_W {
    pub cb_size: u32,
    pub flags: u32,
    pub flags_ex: u32,
    pub hwnd_parent: HWND,
    pub install_msg_handler: *const c_void,
    pub install_msg_handler_context: *const c_void,
    pub file_queue: HANDLE,
    pub class_install_reserved: usize,
    pub reserved: u32,
    pub driver_path: [u16; 260],
}

#[repr(C)]
pub(super) struct SERVICE_STATUS_PROCESS {
    pub dw_service_type: u32,
    pub dw_current_state: u32,
    pub dw_controls_accepted: u32,
    pub dw_win32_exit_code: u32,
    pub dw_service_specific_exit_code: u32,
    pub dw_check_point: u32,
    pub dw_wait_hint: u32,
    pub dw_process_id: u32,
    pub dw_service_flags: u32,
}

#[repr(C)]
pub(super) struct SERVICE_STATUS {
    pub dw_service_type: u32,
    pub dw_current_state: u32,
    pub dw_controls_accepted: u32,
    pub dw_win32_exit_code: u32,
    pub dw_service_specific_exit_code: u32,
    pub dw_check_point: u32,
    pub dw_wait_hint: u32,
}

#[repr(C)]
pub(super) struct PROCESSENTRY32W {
    pub dw_size: u32,
    pub cnt_usage: u32,
    pub th32_process_id: u32,
    pub th32_default_heap_id: usize,
    pub th32_module_id: u32,
    pub cnt_threads: u32,
    pub th32_parent_process_id: u32,
    pub pc_pri_class_base: i32,
    pub dw_flags: u32,
    pub sz_exe_file: [u16; 260],
}

#[repr(C)]
pub(super) struct SECURITY_ATTRIBUTES {
    pub n_length: u32,
    pub lp_security_descriptor: *mut c_void,
    pub b_inherit_handle: i32,
}

#[repr(C)]
pub(super) struct STARTUPINFOW {
    pub cb: u32,
    pub lp_reserved: *mut u16,
    pub lp_desktop: *mut u16,
    pub lp_title: *mut u16,
    pub dw_x: u32,
    pub dw_y: u32,
    pub dw_x_size: u32,
    pub dw_y_size: u32,
    pub dw_x_count_chars: u32,
    pub dw_y_count_chars: u32,
    pub dw_fill_attribute: u32,
    pub dw_flags: u32,
    pub w_show_window: u16,
    pub cb_reserved2: u16,
    pub lp_reserved2: *mut u8,
    pub h_std_input: HANDLE,
    pub h_std_output: HANDLE,
    pub h_std_error: HANDLE,
}

#[repr(C)]
pub(super) struct PROCESS_INFORMATION {
    pub h_process: HANDLE,
    pub h_thread: HANDLE,
    pub dw_process_id: u32,
    pub dw_thread_id: u32,
}

extern "system" {
    pub(super) fn RegOpenKeyExW(hKey: HKEY, lpSubKey: *const u16, ulOptions: u32, samDesired: u32, phkResult: *mut HKEY) -> i32;
    pub(super) fn RegCreateKeyExW(
        hKey: HKEY, lpSubKey: *const u16, Reserved: u32, lpClass: *mut u16, dwOptions: u32,
        samDesired: u32, lpSecurityAttributes: *const c_void, phkResult: *mut HKEY, lpdwDisposition: *mut u32,
    ) -> i32;
    pub(super) fn RegQueryValueExW(
        hKey: HKEY, lpValueName: *const u16, lpReserved: *mut u32, lpType: *mut u32,
        lpData: *mut u8, lpcbData: *mut u32,
    ) -> i32;
    pub(super) fn RegSetValueExW(
        hKey: HKEY, lpValueName: *const u16, Reserved: u32, dwType: u32, lpData: *const u8, cbData: u32,
    ) -> i32;
    pub(super) fn RegDeleteValueW(hKey: HKEY, lpValueName: *const u16) -> i32;
    pub(super) fn RegDeleteTreeW(hKey: HKEY, lpSubKey: *const u16) -> i32;
    pub(super) fn RegDeleteKeyExW(hKey: HKEY, lpSubKey: *const u16, samDesired: u32, Reserved: u32) -> i32;
    pub(super) fn RegEnumKeyExW(
        hKey: HKEY, dwIndex: u32, lpName: *mut u16, lpcchName: *mut u32, lpReserved: *mut u32,
        lpClass: *mut u16, lpcchClass: *mut u32, lpftLastWriteTime: *mut c_void,
    ) -> i32;
    pub(super) fn RegCloseKey(hKey: HKEY) -> i32;

    pub(super) fn OpenSCManagerW(lpMachineName: *const u16, lpDatabaseName: *const u16, dwDesiredAccess: u32) -> SC_HANDLE;
    pub(super) fn OpenServiceW(hSCManager: SC_HANDLE, lpServiceName: *const u16, dwDesiredAccess: u32) -> SC_HANDLE;
    pub(super) fn StartServiceW(hService: SC_HANDLE, dwNumServiceArgs: u32, lpServiceArgVectors: *const *const u16) -> i32;
    pub(super) fn DeleteService(hService: SC_HANDLE) -> i32;
    pub(super) fn ControlService(hService: SC_HANDLE, dwControl: u32, lpServiceStatus: *mut SERVICE_STATUS) -> i32;
    pub(super) fn QueryServiceStatusEx(
        hService: SC_HANDLE, InfoLevel: u32, lpBuffer: *mut u8, cbBufSize: u32, pcbBytesNeeded: *mut u32,
    ) -> i32;
    pub(super) fn CloseServiceHandle(hSCObject: SC_HANDLE) -> i32;

    pub(super) fn SetupDiGetClassDevsW(ClassGuid: *const GUID, Enumerator: *const u16, hwndParent: HWND, Flags: u32) -> HANDLE;
    pub(super) fn SetupDiCreateDeviceInfoList(ClassGuid: *const GUID, hwndParent: HWND) -> HANDLE;
    pub(super) fn SetupDiOpenDeviceInfoW(
        DeviceInfoSet: HANDLE, DeviceInstanceId: *const u16, hwndParent: HWND, OpenFlags: u32, DeviceInfoData: *mut SP_DEVINFO_DATA,
    ) -> i32;
    pub(super) fn SetupDiEnumDeviceInfo(DeviceInfoSet: HANDLE, MemberIndex: u32, DeviceInfoData: *mut SP_DEVINFO_DATA) -> i32;
    pub(super) fn SetupDiGetDeviceRegistryPropertyW(
        DeviceInfoSet: HANDLE, DeviceInfoData: *const SP_DEVINFO_DATA, Property: u32,
        PropertyRegDataType: *mut u32, PropertyBuffer: *mut u8, PropertyBufferSize: u32, RequiredSize: *mut u32,
    ) -> i32;
    pub(super) fn SetupDiGetDeviceInstanceIdW(
        DeviceInfoSet: HANDLE, DeviceInfoData: *const SP_DEVINFO_DATA,
        DeviceInstanceId: *mut u16, DeviceInstanceIdSize: u32, RequiredSize: *mut u32,
    ) -> i32;
    pub(super) fn SetupDiSetClassInstallParamsW(
        DeviceInfoSet: HANDLE, DeviceInfoData: *const SP_DEVINFO_DATA,
        ClassInstallParams: *const SP_CLASSINSTALL_HEADER, ClassInstallParamsSize: u32,
    ) -> i32;
    pub(super) fn SetupDiCallClassInstaller(
        InstallFunction: u32, DeviceInfoSet: HANDLE, DeviceInfoData: *const SP_DEVINFO_DATA,
    ) -> i32;
    pub(super) fn SetupDiGetDeviceInstallParamsW(
        DeviceInfoSet: HANDLE, DeviceInfoData: *const SP_DEVINFO_DATA, DeviceInstallParams: *mut SP_DEVINSTALL_PARAMS_W,
    ) -> i32;
    pub(super) fn SetupDiDestroyDeviceInfoList(DeviceInfoSet: HANDLE) -> i32;
    pub(super) fn SetupGetInfDriverStoreLocationW(
        InfFileName: *const u16, AlternatePlatformInfo: *const c_void, LocaleName: *const u16,
        ReturnBuffer: *mut u16, ReturnBufferSize: u32, RequiredSize: *mut u32,
    ) -> i32;
    pub(super) fn CM_Get_DevNode_Status(pulStatus: *mut u32, pulProblemNumber: *mut u32, dnDevInst: u32, ulFlags: u32) -> u32;

    pub(super) fn CreateToolhelp32Snapshot(dwFlags: u32, th32ProcessID: u32) -> HANDLE;
    pub(super) fn Process32FirstW(hSnapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> i32;
    pub(super) fn Process32NextW(hSnapshot: HANDLE, lppe: *mut PROCESSENTRY32W) -> i32;
    pub(super) fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> HANDLE;
    pub(super) fn TerminateProcess(hProcess: HANDLE, uExitCode: u32) -> i32;
    pub(super) fn CreateJobObjectW(lpJobAttributes: *const c_void, lpName: *const u16) -> HANDLE;
    pub(super) fn AssignProcessToJobObject(hJob: HANDLE, hProcess: HANDLE) -> i32;
    pub(super) fn TerminateJobObject(hJob: HANDLE, uExitCode: u32) -> i32;
    pub(super) fn CloseHandle(hObject: HANDLE) -> i32;

    pub(super) fn MsiSetInternalUI(dwUILevel: u32, phWnd: *mut HWND) -> u32;
    pub(super) fn MsiEnumRelatedProductsW(lpUpgradeCode: *const u16, dwReserved: u32, iProductIndex: u32, lpProductBuf: *mut u16) -> u32;
    pub(super) fn MsiConfigureProductExW(szProduct: *const u16, iInstallLevel: i32, eInstallState: i32, szCommandLine: *const u16) -> u32;

    pub(super) fn SHChangeNotify(wEventId: i32, uFlags: u32, dwItem1: *const c_void, dwItem2: *const c_void);
    pub(super) fn SendMessageTimeoutW(
        hWnd: HWND, Msg: u32, wParam: usize, lParam: isize, fuFlags: u32, uTimeout: u32, lpdwResult: *mut usize,
    ) -> isize;

    pub(super) fn GetSystemMetrics(nIndex: i32) -> i32;
    pub(super) fn GetLastError() -> u32;
    pub(super) fn GetTickCount64() -> u64;
    pub(super) fn SetDefaultDllDirectories(DirectoryFlags: u32) -> i32;

    pub(super) fn CreateFileW(
        lpFileName: *const u16, dwDesiredAccess: u32, dwShareMode: u32,
        lpSecurityAttributes: *const SECURITY_ATTRIBUTES, dwCreationDisposition: u32,
        dwFlagsAndAttributes: u32, hTemplateFile: HANDLE,
    ) -> HANDLE;
    pub(super) fn CreateProcessW(
        lpApplicationName: *const u16, lpCommandLine: *mut u16,
        lpProcessAttributes: *const c_void, lpThreadAttributes: *const c_void,
        bInheritHandles: i32, dwCreationFlags: u32, lpEnvironment: *const c_void,
        lpCurrentDirectory: *const u16, lpStartupInfo: *const STARTUPINFOW,
        lpProcessInformation: *mut PROCESS_INFORMATION,
    ) -> i32;
    pub(super) fn WaitForSingleObject(hHandle: HANDLE, dwMilliseconds: u32) -> u32;
    pub(super) fn WaitForMultipleObjects(nCount: u32, lpHandles: *const HANDLE, bWaitAll: i32, dwMilliseconds: u32) -> u32;
    pub(super) fn ResumeThread(hThread: HANDLE) -> u32;
    pub(super) fn GetExitCodeProcess(hProcess: HANDLE, lpExitCode: *mut u32) -> i32;
    pub(super) fn MultiByteToWideChar(
        CodePage: u32, dwFlags: u32, lpMultiByteStr: *const u8, cbMultiByte: i32,
        lpWideCharStr: *mut u16, cchWideChar: i32,
    ) -> i32;

    pub(super) fn OpenClipboard(hWndNewOwner: HWND) -> i32;
    pub(super) fn EmptyClipboard() -> i32;
    pub(super) fn SetClipboardData(uFormat: u32, hMem: HANDLE) -> HANDLE;
    pub(super) fn CloseClipboard() -> i32;
    pub(super) fn GlobalAlloc(uFlags: u32, dwBytes: usize) -> HANDLE;
    pub(super) fn GlobalLock(hMem: HANDLE) -> *mut u8;
    pub(super) fn GlobalUnlock(hMem: HANDLE) -> i32;
    pub(super) fn GlobalFree(hMem: HANDLE) -> HANDLE;

    pub(super) fn CryptQueryObject(
        dwObjectType: u32,
        pvObject: *const c_void,
        dwExpectedContentTypeFlags: u32,
        dwExpectedFormatTypeFlags: u32,
        dwFlags: u32,
        pdwMsgAndCertEncodingType: *mut u32,
        pdwContentType: *mut u32,
        pdwFormatType: *mut u32,
        phCertStore: *mut HANDLE,
        phMsg: *mut HANDLE,
        ppvContext: *mut *const c_void,
    ) -> i32;
    pub(super) fn CertEnumCertificatesInStore(hCertStore: HANDLE, pPrevCertContext: *const c_void) -> *const c_void;
    pub(super) fn CertFreeCertificateContext(pCertContext: *const c_void) -> i32;
    pub(super) fn CertGetCertificateContextProperty(
        pCertContext: *const c_void,
        dwPropId: u32,
        pvData: *mut u8,
        pcbData: *mut u32,
    ) -> i32;
    pub(super) fn CertCloseStore(hCertStore: HANDLE, dwFlags: u32) -> i32;
    pub(super) fn CryptMsgClose(hCryptMsg: HANDLE) -> i32;
    pub(super) fn CertOpenStore(
        lpszStoreProvider: *const c_void,
        dwEncodingType: u32,
        hCryptProv: usize,
        dwFlags: u32,
        pvPara: *const c_void,
    ) -> HANDLE;
    pub(super) fn CertAddCertificateContextToStore(
        hCertStore: HANDLE,
        pCertContext: *const c_void,
        dwAddDisposition: u32,
        ppStoreContext: *mut *const c_void,
    ) -> i32;
    pub(super) fn CertDuplicateCertificateContext(pCertContext: *const c_void) -> *const c_void;
    pub(super) fn CertDeleteCertificateFromStore(pCertContext: *const c_void) -> i32;
}

#[repr(C)]
pub(super) struct CATALOG_INFO {
    pub(super) cbStruct: u32,
    pub(super) wszCatalogFile: [u16; 260],
}

extern "system" {
    pub(super) fn CryptCATAdminAcquireContext2(
        phCatAdmin: *mut HANDLE,
        pgSubsystem: *const GUID,
        pwszHashAlgorithm: *const u16,
        pStrongHashPolicy: *const c_void,
        dwFlags: u32,
    ) -> i32;
    pub(super) fn CryptCATAdminAddCatalog(
        hCatAdmin: HANDLE,
        pwszCatalogFile: *const u16,
        pwszSelectBaseName: *const u16,
        dwFlags: u32,
    ) -> HANDLE;
    pub(super) fn CryptCATAdminRemoveCatalog(
        hCatAdmin: HANDLE,
        pwszCatalogFile: *const u16,
        dwFlags: u32,
    ) -> i32;
    pub(super) fn CryptCATCatalogInfoFromContext(
        hCatInfo: HANDLE,
        psCatInfo: *mut CATALOG_INFO,
        dwFlags: u32,
    ) -> i32;
    pub(super) fn CryptCATAdminReleaseCatalogContext(
        hCatAdmin: HANDLE,
        hCatInfo: HANDLE,
        dwFlags: u32,
    ) -> i32;
    pub(super) fn CryptCATAdminReleaseContext(hCatAdmin: HANDLE, dwFlags: u32) -> i32;
}
