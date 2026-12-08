"""Shared test helpers and script imports for OpenFrankenDriver pipeline tests."""

import argparse
import io
import json
import os
import re
import shutil
import struct
import sys
import tempfile
import unittest
import zipfile
from unittest import mock

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCRIPTS_DIR = os.path.join(REPO_ROOT, "scripts")
TOOLS_DIR = os.path.join(REPO_ROOT, "tools")
for _d in (SCRIPTS_DIR, TOOLS_DIR):
    if _d not in sys.path:
        sys.path.insert(0, _d)

import audit_guards  # noqa: E402
import build  # noqa: E402
import inf_utils  # noqa: E402
import inject  # noqa: E402
import nvcpl_pkg  # noqa: E402
import pack_showcase_v12  # noqa: E402
import physx_pkg  # noqa: E402
import prune  # noqa: E402
import release  # noqa: E402
import rust_build  # noqa: E402
import signing  # noqa: E402
import smoke_check  # noqa: E402
import sync_release_docs  # noqa: E402
import vhd_verify  # noqa: E402


def _create_minimal_smoke_pkg(
    td,
    profile,
    display_inf="nv_dispi.inf",
    catalog_file="nv_disp.cat",
    rm_value="1",
    include_msvcrt=False,
    extra_meta=None,
    physx_copy_files=None,
):
    """Seed minimal synthetic unpacked driver package structure for smoke_check/prune unit tests."""
    dirs = ["Display.Driver", "Display.NVCPL", "PhysX", "HDAudio", "NVProfileInspector", "FrankenDriver", "Showcase"]
    if include_msvcrt:
        dirs.append("MSVCRT")
    for d in dirs:
        os.makedirs(os.path.join(td, d), exist_ok=True)
    with open(os.path.join(td, "Display.Driver", display_inf), "w", encoding="utf-8") as f:
        f.write(
            f"[Version]\nCatalogFile = {catalog_file}\n"
            f"[Sec_AddReg]\nHKR,,RM1457588,%REG_DWORD%,{rm_value}\n; OpenFrankenDriver\n"
        )
    with open(os.path.join(td, "Display.Driver", catalog_file), "wb") as f:
        f.write(b"CAT")
    with open(os.path.join(td, "uninstaller.exe"), "wb") as f:
        f.write(b"MZ")
    with open(os.path.join(td, "FrankenDriver", "FrankenDriver.cer"), "wb") as f:
        f.write(b"CER")
    with open(os.path.join(td, "HDAudio", "nvhda.inf"), "w", encoding="utf-8") as f:
        f.write("[Version]\n")
    with open(os.path.join(td, "PhysX", "physx_manifest.json"), "w", encoding="utf-8") as f:
        json.dump(
            {"version": "10.0", "registries": [{"view": "x64"}], "copy_files": list(physx_copy_files or [])},
            f,
        )
    meta_doc = {"driver_version": "650.00"}
    if extra_meta:
        meta_doc.update(extra_meta)
    with open(os.path.join(td, "Showcase", "package_meta.json"), "w", encoding="utf-8") as f:
        json.dump(meta_doc, f)
    good_pe = _make_synthetic_pe(["KERNEL32.dll"])
    for nf in profile["nvcpl"]["files"]:
        with open(os.path.join(td, "Display.NVCPL", nf), "wb") as f:
            f.write(good_pe if nf.endswith((".exe", ".dll")) else b"txt")
    for npf in profile["nvpi"]["files"]:
        with open(os.path.join(td, "NVProfileInspector", npf), "wb") as f:
            f.write(b"nvpi")


def _min_pe_machine(mach=0x8664):
    """Build a tiny valid PE header with the requested `Machine` field (default AMD64)."""
    buf = bytearray(0xC0)
    buf[0:2] = b"MZ"
    struct.pack_into("<I", buf, 0x3C, 0x80)
    buf[0x80:0x84] = b"PE\x00\x00"
    struct.pack_into("<H", buf, 0x84, mach)
    return bytes(buf)


def _make_synthetic_pe(imported_dlls):
    """Build a minimal valid PE32+ image importing `imported_dlls` for unit tests."""
    pe_off = 0x80
    opt_sz = 240
    sec_off = pe_off + 24 + opt_sz
    raw_addr = 0x200
    virt_addr = 0x1000
    # Layout inside .rdata section:
    # descriptors: (len(imported_dlls) + 1) * 20 bytes starting at virt_addr
    desc_area_sz = (len(imported_dlls) + 1) * 20
    str_cursor = desc_area_sz
    sec_buf = bytearray(desc_area_sz)
    for idx, dll in enumerate(imported_dlls):
        name_rva = virt_addr + str_cursor
        raw_name = dll.encode("ascii") + b"\x00"
        sec_buf.extend(raw_name)
        struct.pack_into("<IIIII", sec_buf, idx * 20, 0, 0, 0, name_rva, 1)
        str_cursor += len(raw_name)
    buf = bytearray(raw_addr + len(sec_buf))
    buf[0:2] = b"MZ"
    struct.pack_into("<I", buf, 0x3C, pe_off)
    buf[pe_off : pe_off + 4] = b"PE\x00\x00"
    struct.pack_into("<H", buf, pe_off + 4, 0x8664)  # Machine: AMD64
    struct.pack_into("<H", buf, pe_off + 6, 1)  # NumberOfSections
    struct.pack_into("<H", buf, pe_off + 20, opt_sz)  # SizeOfOptionalHeader
    opt_off = pe_off + 24
    struct.pack_into("<H", buf, opt_off, 0x20B)  # PE32+
    struct.pack_into("<I", buf, opt_off + 108, 16)  # NumberOfRvaAndSizes
    struct.pack_into("<II", buf, opt_off + 112 + 8, virt_addr, desc_area_sz)
    struct.pack_into(
        "<8sIIII",
        buf,
        sec_off,
        b".rdata\x00\x00",
        len(sec_buf),
        virt_addr,
        len(sec_buf),
        raw_addr,
    )
    buf[raw_addr:] = sec_buf
    return bytes(buf)

