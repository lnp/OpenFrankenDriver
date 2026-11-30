"""Win32 Display.NVCPL extraction from Appx/MSIX/Bundle packages and PE import verification."""

import glob
import io
import os
import struct
import zipfile

_KNOWN_WIN_SYSTEM_DLLS = {
    "advapi32.dll", "bcrypt.dll", "cfgmgr32.dll", "comctl32.dll", "comdlg32.dll",
    "crypt32.dll", "d3d11.dll", "dbghelp.dll", "dwmapi.dll", "dxgi.dll",
    "gdi32.dll", "gdiplus.dll", "imm32.dll", "iphlpapi.dll", "kernel32.dll",
    "msimg32.dll", "msvcrt.dll", "netapi32.dll", "ntdll.dll", "ole32.dll",
    "oleacc.dll", "oleaut32.dll", "oledlg.dll", "opengl32.dll", "powrprof.dll",
    "psapi.dll", "rpcrt4.dll", "secur32.dll", "setupapi.dll", "shell32.dll",
    "shlwapi.dll", "ucrtbase.dll", "uiautomationcore.dll", "user32.dll",
    "userenv.dll", "uxtheme.dll", "version.dll", "winhttp.dll", "winmm.dll",
    "winspool.drv", "ws2_32.dll", "wtsapi32.dll",
    # System32 / DriverStore NVIDIA user-mode libraries
    "nvcpl.dll", "nvapi64.dll", "nvapi.dll",
}


def read_pe_imports(data):
    """Return lowercase imported DLL basenames parsed from a PE/PE32+ binary."""
    if len(data) < 0x40 or data[:2] != b"MZ":
        return []
    pe_off = struct.unpack_from("<I", data, 0x3C)[0]
    if pe_off + 24 > len(data) or data[pe_off : pe_off + 4] != b"PE\x00\x00":
        return []
    nsec = struct.unpack_from("<H", data, pe_off + 6)[0]
    opt_sz = struct.unpack_from("<H", data, pe_off + 20)[0]
    opt_off = pe_off + 24
    if opt_off + 2 > len(data):
        return []
    magic = struct.unpack_from("<H", data, opt_off)[0]
    dd_off = opt_off + (112 if magic == 0x20B else 96 if magic == 0x10B else -1)
    if dd_off < 0 or dd_off + 16 > len(data):
        return []
    imp_rva, _ = struct.unpack_from("<II", data, dd_off + 8)
    if imp_rva == 0:
        return []

    sec_off = opt_off + opt_sz
    secs = []
    for i in range(nsec):
        off = sec_off + i * 40
        if off + 40 > len(data):
            break
        _, vsz, va, rsz, ra = struct.unpack_from("<8sIIII", data, off)
        secs.append((va, max(vsz, rsz), ra))

    def rva_to_off(rva):
        for va, span, ra in secs:
            if va <= rva < va + span and ra > 0:
                delta = rva - va
                if ra + delta < len(data):
                    return ra + delta
        return None

    desc_off = rva_to_off(imp_rva)
    dlls = []
    while desc_off is not None and desc_off + 20 <= len(data):
        oft, _, _, name_rva, first_thunk = struct.unpack_from("<IIIII", data, desc_off)
        if name_rva == 0 and first_thunk == 0:
            break
        if name_rva != 0:
            no = rva_to_off(name_rva)
            if no is not None:
                end = data.find(b"\x00", no)
                if end > no:
                    dlls.append(data[no:end].decode("ascii", errors="replace").lower())
        desc_off += 20
    return dlls


def verify_nvcpl_pe_imports(file_bytes_by_name):
    """Verify extracted NVCPL EXEs/DLLs have no unbundled non-system DLL imports."""
    present = {k.lower() for k in file_bytes_by_name}
    missing = []
    for fname, raw in sorted(file_bytes_by_name.items()):
        if not fname.lower().endswith((".exe", ".dll")):
            continue
        for dll in read_pe_imports(raw):
            if dll in present or dll in _KNOWN_WIN_SYSTEM_DLLS:
                continue
            if dll.startswith(("api-ms-win-", "ext-ms-win-")):
                continue
            missing.append((fname, dll))
    return missing


def iter_inner_nvcpl_archives(pkg_path):
    """Yield (label, file_bytes_dict_lower) for flat .appx/.msix or nested .msixbundle/.appxbundle."""
    low = pkg_path.lower()
    with zipfile.ZipFile(pkg_path, "r") as zf:
        if low.endswith((".appxbundle", ".msixbundle")):
            inners = [
                i for i in zf.infolist()
                if not i.is_dir() and i.filename.lower().endswith((".appx", ".msix"))
            ]
            inners.sort(
                key=lambda i: (
                    0 if "x64" in i.filename.lower() else (2 if "arm" in i.filename.lower() or "x86" in i.filename.lower() else 1),
                    i.filename.lower(),
                )
            )
            for inner in inners:
                inner_bytes = zf.read(inner)
                with zipfile.ZipFile(io.BytesIO(inner_bytes), "r") as izf:
                    yield f"{pkg_path}::{inner.filename}", {
                        os.path.basename(m.filename).lower(): izf.read(m)
                        for m in izf.infolist()
                        if not m.is_dir()
                    }
        else:
            yield pkg_path, {
                os.path.basename(m.filename).lower(): zf.read(m)
                for m in zf.infolist()
                if not m.is_dir()
            }


def select_nvcpl_appx(unpack_dir, profile):
    """Find best NVCPL .appx/.msix/.appxbundle/.msixbundle containing required Win32 NVCPL files (preferring x64)."""
    nvcpl_cfg = profile.get("nvcpl", {})
    appx_list = []
    for g in nvcpl_cfg.get(
        "appx_globs",
        [
            "Display.Driver/NVCPL/*.appx",
            "Display.Driver/NVCPL/*.msix",
            "Display.Driver/NVCPL/*.msixbundle",
            "Display.Driver/NVCPL/*.appxbundle",
        ],
    ):
        appx_list.extend(sorted(glob.glob(os.path.join(unpack_dir, g.replace("/", os.sep)))))
    if not appx_list:
        return None, set()
    req = [f.lower() for f in nvcpl_cfg.get("files", ["nvcplui.exe", "nvcpluir.dll"])]
    appx_sorted = sorted(
        appx_list,
        key=lambda p: (
            0 if "x64" in os.path.basename(p).lower() else 1,
            1 if p.lower().endswith("bundle") else 0,
            os.path.basename(p).lower(),
        ),
    )
    best = appx_sorted[0]
    best_names = set()
    for cand in appx_sorted:
        try:
            for _label, files_map in iter_inner_nvcpl_archives(cand):
                names = set(files_map.keys())
                if all(r in names for r in req):
                    return cand, names
                if len(names) > len(best_names):
                    best = cand
                    best_names = names
        except Exception:
            continue
    return best, best_names


def extract_nvcpl_files(unpack_dir, dst_dir, profile):
    """Extract Win32 Display.NVCPL binaries from .appx/.msix or bundle and verify PE imports."""
    nvcpl_cfg = profile.get("nvcpl", {})
    cpl_files = list(nvcpl_cfg.get("files", ["nvcplui.exe", "nvcpluir.dll", "nvImage.dll", "NvGpuUtilization.exe", "EULA.txt"]))
    appx_path, _ = select_nvcpl_appx(unpack_dir, profile)
    if not appx_path:
        raise RuntimeError("No Control Panel .appx/.msix/.bundle found under Display.Driver/NVCPL/!")

    req_low = [f.lower() for f in cpl_files]
    chosen_map = None
    fallback_map = {}
    for _, files_map in iter_inner_nvcpl_archives(appx_path):
        if all(r in files_map for r in req_low):
            chosen_map = files_map
            break
        if len(files_map) > len(fallback_map):
            fallback_map = files_map
    files_map = chosen_map if chosen_map is not None else fallback_map

    os.makedirs(dst_dir, exist_ok=True)
    extracted_bytes = {}
    for name in cpl_files:
        raw = files_map.get(name.lower())
        if raw is None:
            raise RuntimeError(f"Missing {name} inside {appx_path}")
        with open(os.path.join(dst_dir, name), "wb") as dst_f:
            dst_f.write(raw)
        extracted_bytes[name] = raw

    missing_imp = verify_nvcpl_pe_imports(extracted_bytes)
    if missing_imp:
        raise RuntimeError(f"Unbundled NVCPL PE DLL import(s) detected: {missing_imp}")
    return cpl_files
