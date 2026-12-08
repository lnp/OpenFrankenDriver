"""Win32 Display.NVCPL extraction from Appx/MSIX/Bundle packages and PE import verification."""

import glob
import io
import os
import re
import shutil
import struct
import zipfile

_KNOWN_WIN_SYSTEM_DLLS = {
    "advapi32.dll", "bcrypt.dll", "bcryptprimitives.dll", "cfgmgr32.dll", "combase.dll", "comctl32.dll",
    "comdlg32.dll", "concrt140.dll", "crypt32.dll", "cryptbase.dll", "d2d1.dll", "d3d9.dll", "d3d11.dll",
    "d3d12.dll", "dbgeng.dll", "dbghelp.dll", "dcomp.dll", "dwmapi.dll", "dwrite.dll", "dxcore.dll", "dxgi.dll",
    "dxva2.dll", "gdi32.dll", "gdiplus.dll", "imm32.dll", "iphlpapi.dll", "kernel32.dll", "kernelbase.dll",
    "msimg32.dll", "msvcp140.dll", "msvcp140_1.dll", "msvcp140_2.dll", "msvcp140_atomic_wait.dll", "msvcrt.dll", "ncrypt.dll", "netapi32.dll", "ntdll.dll",
    "ole32.dll", "oleacc.dll", "oleaut32.dll", "oledlg.dll", "opengl32.dll", "powrprof.dll", "propsys.dll",
    "psapi.dll", "rpcrt4.dll", "sechost.dll", "secur32.dll", "setupapi.dll", "shcore.dll", "shell32.dll",
    "shlwapi.dll", "ucrtbase.dll", "uiautomationcore.dll", "user32.dll",
    "userenv.dll", "uxtheme.dll", "vcruntime140.dll", "vcruntime140_1.dll", "vcruntime140_threads.dll",
    "version.dll", "winbrand.dll", "windowscodecs.dll", "winhttp.dll", "wininet.dll", "winmm.dll", "winspool.drv",
    "wintrust.dll", "ws2_32.dll", "wtsapi32.dll", "xmllite.dll",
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
    dd_rel = 112 if magic == 0x20B else 96 if magic == 0x10B else -1
    if dd_rel < 0:
        return []
    rva_cnt_off = opt_off + (108 if magic == 0x20B else 92)
    dd_off = opt_off + dd_rel
    if opt_sz < dd_rel + 16 or dd_off + 16 > len(data) or rva_cnt_off + 4 > opt_off + opt_sz:
        return []
    num_rva = struct.unpack_from("<I", data, rva_cnt_off)[0]
    if num_rva < 2:
        return []
    imp_rva, _ = struct.unpack_from("<II", data, dd_off + 8)
    delay_rva, _ = (
        struct.unpack_from("<II", data, dd_off + 13 * 8)
        if num_rva > 13 and dd_off + 14 * 8 <= min(len(data), opt_off + opt_sz)
        else (0, 0)
    )
    if imp_rva == 0 and delay_rva == 0:
        return []

    image_base = (
        struct.unpack_from("<Q", data, opt_off + 24)[0]
        if magic == 0x20B and opt_off + 32 <= opt_off + opt_sz
        else struct.unpack_from("<I", data, opt_off + 28)[0]
        if opt_off + 32 <= opt_off + opt_sz
        else 0
    )

    sec_off = opt_off + opt_sz
    secs = []
    for i in range(nsec):
        off = sec_off + i * 40
        if off + 40 > len(data):
            break
        _, vsz, va, rsz, ra = struct.unpack_from("<8sIIII", data, off)
        secs.append((va, rsz, ra))

    def rva_to_off(rva):
        for va, rsz, ra in secs:
            if rsz > 0 and ra > 0 and va <= rva < va + rsz:
                delta = rva - va
                if ra + delta < len(data):
                    return ra + delta
        return None

    dlls = []
    seen = set()

    def _add_dll_name(name_rva):
        if name_rva == 0:
            return
        no = rva_to_off(name_rva)
        if no is not None:
            end = data.find(b"\x00", no)
            if end > no:
                dn = data[no:end].decode("ascii", errors="replace").lower()
                if dn and dn not in seen:
                    seen.add(dn)
                    dlls.append(dn)

    if imp_rva != 0:
        desc_off = rva_to_off(imp_rva)
        while desc_off is not None and desc_off + 20 <= len(data):
            oft, _, _, name_rva, first_thunk = struct.unpack_from("<IIIII", data, desc_off)
            if name_rva == 0 and first_thunk == 0:
                break
            _add_dll_name(name_rva)
            desc_off += 20

    # IMAGE_DIRECTORY_ENTRY_DELAY_IMPORT (index 13, 32-byte ImgDelayDescr entries)
    if delay_rva != 0:
        d_off = rva_to_off(delay_rva)
        while d_off is not None and d_off + 32 <= len(data):
            gr_attrs, name_val, _, _, _, _, _, _ = struct.unpack_from("<8I", data, d_off)
            if gr_attrs == 0 and name_val == 0:
                break
            if name_val != 0:
                rva = name_val if (gr_attrs & 1) else max(0, name_val - image_base)
                _add_dll_name(rva)
            d_off += 32

    return dlls


def _pe_machine(raw):
    if len(raw) >= 0x40 and raw[:2] == b"MZ":
        pe_off = struct.unpack_from("<I", raw, 0x3C)[0]
        if pe_off + 6 <= len(raw) and raw[pe_off : pe_off + 4] == b"PE\x00\x00":
            return struct.unpack_from("<H", raw, pe_off + 4)[0]
    return None


def _is_x64_core_map(files_map, req_core):
    for req_name in req_core:
        raw = files_map.get(req_name)
        if raw is not None:
            mach = _pe_machine(raw)
            if mach is not None and mach != 0x8664:
                return False
    return True


def verify_nvcpl_pe_imports(file_bytes_by_name):
    """Verify NVCPL EXEs and code DLLs (IAT-imported / required) are x64 with no unbundled non-system DLL imports."""
    present = {k.lower() for k in file_bytes_by_name}
    imports_by_file = {}
    code_dlls = {"nvcpluir.dll"}
    for fname, raw in sorted(file_bytes_by_name.items()):
        low = fname.lower()
        if not low.endswith((".exe", ".dll")):
            continue
        imps = read_pe_imports(raw)
        imports_by_file[fname] = imps
        code_dlls.update(imps)

    host_sys32 = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "System32")
    missing = []
    for fname, raw in sorted(file_bytes_by_name.items()):
        low = fname.lower()
        if not low.endswith((".exe", ".dll")):
            continue
        must_be_x64 = low.endswith(".exe") or low in code_dlls
        if must_be_x64:
            if (mach := _pe_machine(raw)) is not None and mach != 0x8664:
                missing.append((fname, f"non-x64 Machine=0x{mach:04X}"))
        for dll in imports_by_file.get(fname, []):
            if dll in present or dll in _KNOWN_WIN_SYSTEM_DLLS:
                continue
            if dll.startswith(("api-ms-win-", "ext-ms-win-")):
                continue
            if os.name == "nt" and not dll.startswith(("nv", "cuda")) and os.path.isfile(os.path.join(host_sys32, dll)):
                continue
            missing.append((fname, dll))
    return missing


def _arch_rank(name):
    low = name.replace("\\", "/").lower()
    if re.search(r"(?:^|[./_-])(x64|amd64|x86_64)(?:[./_-]|$)", low):
        return 0
    if re.search(r"(?:^|[./_-])(x86|arm64|arm)(?:[./_-]|$)", low):
        return 2
    return 1


def _zip_member_prio(norm):
    low = norm.lower()
    if "/" not in norm:
        return 0
    if "/en-us/" in f"/{low}":
        return 1
    return 2


def _collect_zip_members_with_names(zf, wanted_basenames=None, orig_names=None):
    files_map = {}
    orig_map = orig_names if orig_names is not None else {}
    seen_meta = {}
    wanted_set = {w.lower() for w in wanted_basenames} if wanted_basenames is not None else None
    members = []
    for m in zf.infolist():
        if m.is_dir():
            continue
        norm = m.filename.replace("\\", "/")
        key = norm.rsplit("/", 1)[-1].lower()
        if wanted_set is not None and key not in wanted_set:
            continue
        members.append(m)
    # Locale priority: package root > en-US > other nested folders
    def _sort_key(m):
        norm = m.filename.replace("\\", "/")
        return (_zip_member_prio(norm), norm.count("/"), norm.lower())

    members.sort(key=_sort_key)
    for m in members:
        norm = m.filename.replace("\\", "/")
        base_orig = norm.rsplit("/", 1)[-1]
        key = base_orig.lower()
        prio = _zip_member_prio(norm)
        raw = zf.read(m)
        if key in files_map:
            prev_prio, prev_norm = seen_meta[key]
            if prev_prio == prio and files_map[key] != raw:
                raise RuntimeError(
                    f"NVCPL archive basename collision at priority {prio} for '{key}': '{prev_norm}' vs '{norm}'"
                )
            continue
        files_map[key] = raw
        orig_map[key] = base_orig
        seen_meta[key] = (prio, norm)
    return files_map, orig_map


def _collect_zip_members(zf, wanted_basenames=None):
    files_map, _ = _collect_zip_members_with_names(zf, wanted_basenames=wanted_basenames)
    return files_map


def _iter_inner_zip_files(pkg_path):
    """Yield `(label, zipfile.ZipFile)` for flat `.appx`/`.msix` or nested `.msixbundle`/`.appxbundle`."""
    low = pkg_path.lower()
    with zipfile.ZipFile(pkg_path, "r") as zf:
        if low.endswith((".appxbundle", ".msixbundle")):
            inners = [
                i for i in zf.infolist()
                if not i.is_dir() and i.filename.lower().endswith((".appx", ".msix"))
            ]
            inners.sort(key=lambda i: (_arch_rank(i.filename), i.filename.lower()))
            for inner in inners:
                inner_bytes = zf.read(inner)
                with zipfile.ZipFile(io.BytesIO(inner_bytes), "r") as izf:
                    yield f"{pkg_path}::{inner.filename}", izf
        else:
            yield pkg_path, zf


def _resolve_transitive_pe_members(izf, seed_map, orig_names=None):
    """Pull any transitive DLL imports present inside `izf` alongside seeded NVCPL binaries."""
    resolved = dict(seed_map)
    scanned = set()
    while True:
        needed = set()
        needed_optional = set()
        for key, raw in list(resolved.items()):
            if key in scanned or not key.endswith((".exe", ".dll")):
                continue
            scanned.add(key)
            for dll in read_pe_imports(raw):
                if dll in resolved or dll.startswith(("api-ms-win-", "ext-ms-win-")):
                    continue
                if dll in _KNOWN_WIN_SYSTEM_DLLS:
                    if dll.startswith(("vcruntime", "msvcp", "concrt", "vcomp")):
                        needed_optional.add(dll)
                else:
                    needed.add(dll)
        query = needed | needed_optional
        if not query:
            break
        extra, extra_orig = _collect_zip_members_with_names(izf, wanted_basenames=query)
        if not extra:
            break
        resolved.update(extra)
        if orig_names is not None:
            orig_names.update(extra_orig)
    return resolved


_DEFAULT_APPX_GLOBS = [
    "Display.Driver/NVCPL/*.appx",
    "Display.Driver/NVCPL/*.msix",
    "Display.Driver/NVCPL/*.msixbundle",
    "Display.Driver/NVCPL/*.appxbundle",
]
_DEFAULT_NVCPL_FILES = ["nvcplui.exe", "nvcpluir.dll", "nvImage.dll", "NvGpuUtilization.exe", "EULA.txt"]
_DEFAULT_NVCPL_REQUIRED = ["nvcplui.exe", "nvcpluir.dll"]


def _inspect_best_nvcpl_candidate(unpack_dir, profile, resolve_imports=True):
    """Find best x64 NVCPL archive and optionally resolve transitive PE imports in a single pass."""
    nvcpl_cfg = profile.get("nvcpl", {})
    cpl_files = list(nvcpl_cfg.get("files", _DEFAULT_NVCPL_FILES))
    req_core = [f.lower() for f in nvcpl_cfg.get("required_files", _DEFAULT_NVCPL_REQUIRED)]
    appx_list = []
    for g in nvcpl_cfg.get("appx_globs", _DEFAULT_APPX_GLOBS):
        appx_list.extend(sorted(glob.glob(os.path.join(unpack_dir, g.replace("/", os.sep)))))
    if not appx_list:
        return None

    wanted_low = [f.lower() for f in dict.fromkeys([*cpl_files, *req_core])]
    appx_sorted = sorted(
        appx_list,
        key=lambda p: (
            _arch_rank(os.path.basename(p)),
            1 if p.lower().endswith("bundle") else 0,
            os.path.basename(p).lower(),
        ),
    )
    best_path = appx_sorted[0]
    best_names = set()
    best_map = {}
    best_orig_names = {}
    best_score = (0, -1, -1)
    for cand in appx_sorted:
        try:
            merged_bundle_map = {}
            merged_orig_names = {}
            for _label, izf in _iter_inner_zip_files(cand):
                files_map, cand_orig = _collect_zip_members_with_names(izf, wanted_basenames=wanted_low)
                is_x64 = _is_x64_core_map(files_map, req_core)
                if is_x64:
                    names = set(files_map.keys())
                    has_req = 1 if all(r in names for r in req_core) else 0
                    has_all = 1 if all(w in names for w in wanted_low) else 0
                    score = (has_req, has_all, len(names))
                    if score > best_score:
                        best_path = cand
                        best_names = names
                        best_score = score
                        best_orig_names = dict(cand_orig)
                        best_map = (
                            _resolve_transitive_pe_members(izf, files_map, orig_names=best_orig_names)
                            if resolve_imports
                            else files_map
                        )
                        if has_req and has_all:
                            break
                if cand.lower().endswith("bundle"):
                    rank = _arch_rank(os.path.basename(_label.split("::", 1)[-1]))
                    if rank in (0, 1) and files_map:
                        merged_orig_names.update(cand_orig)
                        merged_bundle_map.update(
                            _resolve_transitive_pe_members(izf, files_map, orig_names=merged_orig_names)
                            if resolve_imports
                            else files_map
                        )
            else:
                if merged_bundle_map and _is_x64_core_map(merged_bundle_map, req_core):
                    m_names = set(merged_bundle_map.keys())
                    m_has_req = 1 if all(r in m_names for r in req_core) else 0
                    m_has_all = 1 if all(w in m_names for w in wanted_low) else 0
                    m_score = (m_has_req, m_has_all, len(m_names))
                    if m_score > best_score:
                        best_path = cand
                        best_names = m_names
                        best_score = m_score
                        best_map = merged_bundle_map
                        best_orig_names = merged_orig_names
                continue
            break
        except (zipfile.BadZipFile, OSError, RuntimeError) as exc:
            print(f"[!] Warning: skipping NVCPL candidate {cand}: {exc}")
            continue

    if best_score[0] == 0 and not best_names:
        return None

    missing_imports = verify_nvcpl_pe_imports(best_map) if (resolve_imports and best_map) else []
    return {
        "appx_path": best_path,
        "names": best_names,
        "files_map": best_map,
        "orig_names": best_orig_names,
        "missing_imports": missing_imports,
        "cpl_files": cpl_files,
        "req_core": req_core,
    }


def select_nvcpl_appx(unpack_dir, profile):
    """Find best NVCPL .appx/.msix/.appxbundle/.msixbundle containing required Win32 NVCPL files (preferring x64)."""
    info = _inspect_best_nvcpl_candidate(unpack_dir, profile, resolve_imports=False)
    if not info:
        return None, set()
    return info["appx_path"], info["names"]


def inspect_nvcpl_package(unpack_dir, profile, resolve_imports=True):
    """Select best x64 NVCPL archive and optionally resolve transitive PE imports once."""
    return _inspect_best_nvcpl_candidate(unpack_dir, profile, resolve_imports=resolve_imports)


def extract_nvcpl_files(unpack_dir, dst_dir, profile):
    """Extract Win32 Display.NVCPL binaries from .appx/.msix or bundle and verify PE imports."""
    info = inspect_nvcpl_package(unpack_dir, profile, resolve_imports=True)
    if not info:
        raise RuntimeError("No Control Panel .appx/.msix/.bundle found under Display.Driver/NVCPL/!")
    if info["missing_imports"]:
        raise RuntimeError(f"Unbundled NVCPL PE DLL import(s) detected: {info['missing_imports']}")

    appx_path = info["appx_path"]
    files_map = info["files_map"]
    orig_names = info.get("orig_names", {})
    cpl_files = info["cpl_files"]
    req_core = info["req_core"]
    wanted_low = [f.lower() for f in cpl_files]

    if os.path.isdir(dst_dir):
        shutil.rmtree(dst_dir)
    os.makedirs(dst_dir, exist_ok=True)
    extracted_names = []
    req_set = set(req_core)
    cpl_low_set = set(wanted_low)
    for name in cpl_files:
        raw = files_map.get(name.lower())
        if raw is None:
            if name.lower() in req_set:
                shutil.rmtree(dst_dir, ignore_errors=True)
                raise RuntimeError(f"Missing required {name} inside {appx_path}")
            print(f"[i] Optional NVCPL file absent in archive (skipped): {name}")
            continue
        with open(os.path.join(dst_dir, name), "wb") as dst_f:
            dst_f.write(raw)
        extracted_names.append(name)

    for extra_low in sorted(k for k in files_map if k not in cpl_low_set):
        raw = files_map[extra_low]
        extra_name = orig_names.get(extra_low, extra_low)
        with open(os.path.join(dst_dir, extra_name), "wb") as dst_f:
            dst_f.write(raw)
        extracted_names.append(extra_name)
        print(f"[+] Auto-bundled transitive NVCPL DLL dependency: {extra_name}")

    return extracted_names
