"""Convert NVIDIA `PhysX/PhysX.nvi` into declarative `PhysX/physx_manifest.json`."""

import json
import os
import xml.etree.ElementTree as ET


def parse_physx_nvi(nvi_path, profile=None, ignore_unknown=False):
    """Parse PhysX/PhysX.nvi into an in-memory declarative manifest dictionary without disk writes."""
    if not os.path.isfile(nvi_path):
        raise RuntimeError(f"Missing {nvi_path}")

    profile = profile or {}
    root = ET.parse(nvi_path).getroot()
    vars_map = {}

    def _collect_strings_filtered(parent_el):
        for child in parent_el:
            if child.tag == "if":
                if (child.attrib.get("filter") or "").strip().lower() in ("arm64", "x86", "arm", "wow64"):
                    continue
                _collect_strings_filtered(child)
            elif child.tag == "string":
                if "name" in child.attrib and "value" in child.attrib:
                    vars_map[child.attrib["name"]] = child.attrib["value"]
            else:
                _collect_strings_filtered(child)

    for tag_name in ("properties", "strings"):
        for sec_el in root.findall(tag_name):
            _collect_strings_filtered(sec_el)

    version = (vars_map.get("version") or root.attrib.get("version", "")).strip() or "0.00"

    def expand(val):
        out = val
        for _ in range(3):
            out = out.replace("${{AgeiaSoftwareKey}}", "HKLM\\SOFTWARE\\AGEIA Technologies")
            out = out.replace("${{NvidiaSoftwareKey}}", "HKLM\\SOFTWARE\\NVIDIA Corporation")
            out = out.replace("${{NvidiaProgramFilesX86}}\\PhysX", "${InstallLocation}")
            out = out.replace("${{NvidiaProgramFilesX86}}/PhysX", "${InstallLocation}")
            out = out.replace("${{NvidiaProgramFilesX86}}", "${InstallLocation}")
            out = out.replace("${{InstallLocation}}", "${InstallLocation}")
            for k, v in vars_map.items():
                out = out.replace(f"${{{{{k}}}}}", v)
        if "${{" in out or "}}" in out:
            raise RuntimeError(f"Unexpanded NVI macro in PhysX manifest: {out}")
        return out

    copy_files = []
    registries = []
    path_parts = []
    nvi_upgrade_codes = []

    for prop in root.findall(".//properties/string"):
        pname = prop.attrib.get("name", "").lower()
        pval = prop.attrib.get("value", "").strip()
        if "upgradecode" in pname and pval.startswith("{"):
            nvi_upgrade_codes.append(pval)

    _skip_if_filters = {"arm64", "x86", "arm", "wow64"}
    _pass_if_filters = {"x64", "amd64", "x86_64", "ok"}

    def _iter_phase_elements(parent_el):
        for child in parent_el:
            if child.tag == "if":
                flt = (child.attrib.get("filter") or "").strip().lower()
                when = (child.attrib.get("when") or "").strip().lower()
                extra_attrs = {k: v for k, v in child.attrib.items() if k not in ("filter", "when")}
                if flt in _skip_if_filters or when == "uninstall":
                    print(f"[i] PhysX.nvi skipping <if filter={child.attrib.get('filter')!r} when={child.attrib.get('when')!r}> block.")
                    continue
                if extra_attrs or (when and when != "install") or (flt and flt not in _pass_if_filters):
                    attrs = " ".join(f"{k}={v!r}" for k, v in sorted(child.attrib.items()))
                    msg = f"Unsupported PhysX.nvi conditional <if {attrs}> block."
                    if not ignore_unknown:
                        raise RuntimeError(msg)
                    print(f"[!] {msg} Unwrapping because --ignore-phase-guard is set.")
                if child.attrib:
                    attrs = " ".join(f"{k}={v!r}" for k, v in sorted(child.attrib.items()))
                    print(f"[i] PhysX.nvi flattening conditional <if {attrs}> block.")
                yield from _iter_phase_elements(child)
            else:
                yield child

    phases = root.find("phases")
    if phases is not None:
        expected_children = {
            "copyFiles": {"copyFile"},
            "addRegistries": {"addRegistry"},
            "addRegistries64": {"addRegistry"},
            "AddEnvSettings": {"addPath"},
        }
        ignored_phases = {"confirm-install", "uninstalloldmsi"}
        for st in _iter_phase_elements(phases):
            if (st.attrib.get("when") or "").strip().lower() == "uninstall":
                continue
            phase_name = st.attrib.get("phase", "")
            if st.tag in ("custom", "confirm"):
                if phase_name.strip().lower() not in ignored_phases:
                    msg = f"Unsupported PhysX.nvi phase <{st.tag} phase={phase_name!r}> in {nvi_path}"
                    if ignore_unknown:
                        print(f"[!] WARNING (--ignore-phase-guard): skipping {msg}")
                        continue
                    raise RuntimeError(msg)
                continue
            if st.tag != "standard":
                msg = f"Unsupported PhysX.nvi phase element <{st.tag} phase={phase_name!r}> in {nvi_path}"
                if ignore_unknown:
                    print(f"[!] WARNING (--ignore-phase-guard): skipping {msg}")
                    continue
                raise RuntimeError(msg)
            if phase_name not in expected_children:
                msg = f"Unsupported PhysX.nvi <standard phase={phase_name!r}> in {nvi_path}"
                if ignore_unknown:
                    print(f"[!] WARNING (--ignore-phase-guard): skipping {msg}")
                    continue
                raise RuntimeError(msg)
            allowed = expected_children[phase_name]
            std_children = list(_iter_phase_elements(st))
            kept_children = []
            for child in std_children:
                if child.tag not in allowed:
                    msg = f"Unsupported element <{child.tag}> inside PhysX.nvi phase '{phase_name}'"
                    if ignore_unknown:
                        print(f"[!] WARNING (--ignore-phase-guard): skipping {msg}")
                        continue
                    raise RuntimeError(msg)
                kept_children.append(child)
            if phase_name == "copyFiles":
                for cf in kept_children:
                    src = expand(cf.attrib.get("source", ""))
                    tgt = expand(cf.attrib.get("target", ""))
                    if tgt.startswith("${InstallLocation}\\") or tgt.startswith("${InstallLocation}/"):
                        tgt = tgt[len("${InstallLocation}") + 1:]
                    elif tgt == "${InstallLocation}":
                        tgt = os.path.basename(src)
                    if "${" in tgt:
                        raise RuntimeError(f"Unresolved PhysX copyFile target placeholder: {tgt}")
                    if tgt.endswith(("\\", "/")):
                        tgt = tgt + os.path.basename(src.replace("\\", "/"))
                    if not tgt:
                        raise RuntimeError(f"Empty PhysX copyFile target for source={src!r}")
                    copy_files.append({"source": src, "target": tgt})
            elif phase_name in ("addRegistries", "addRegistries64"):
                view = "x64" if phase_name == "addRegistries64" else "x86"
                for reg in kept_children:
                    registries.append({
                        "view": view,
                        "key": expand(reg.attrib.get("keyName", "")),
                        "value_name": expand(reg.attrib.get("valueName", "")),
                        "type": reg.attrib.get("type", ""),
                        "value": expand(reg.attrib.get("value", "")),
                        "split": reg.attrib.get("split", "|"),
                    })
            elif phase_name == "AddEnvSettings":
                for ap in kept_children:
                    expanded_path = expand(ap.attrib.get("target", "")).strip()
                    if expanded_path and expanded_path not in path_parts:
                        path_parts.append(expanded_path)
    path_add = ";".join(path_parts)

    upgrade_codes = nvi_upgrade_codes or list(profile.get("physx_default_upgrade_codes", []))
    confirm_files = []
    for cf in copy_files:
        tgt = cf["target"]
        if tgt.replace("/", "\\").lower() == "common\\physxloader.dll":
            confirm_files = [tgt]
            break
    if not confirm_files and copy_files:
        dlls = [cf["target"] for cf in copy_files if cf["target"].lower().endswith(".dll")]
        confirm_files = (dlls[:1] if dlls else [copy_files[0]["target"]])

    return {
        "version": version,
        "upgrade_codes": upgrade_codes,
        "copy_files": copy_files,
        "registries": registries,
        "path_add": path_add,
        "confirm_files": confirm_files,
    }


def generate_physx_manifest(unpack_dir, profile, ignore_unknown=False):
    """Convert PhysX/PhysX.nvi into PhysX/physx_manifest.json for the Rust installer."""
    physx_dir = os.path.join(unpack_dir, "PhysX")
    nvi_path = os.path.join(physx_dir, "PhysX.nvi")
    manifest = parse_physx_nvi(nvi_path, profile=profile, ignore_unknown=ignore_unknown)
    out_path = os.path.join(physx_dir, "physx_manifest.json")
    with open(out_path, "w", encoding="utf-8") as f:
        json.dump(manifest, f, indent=2)
    print(f"[+] Generated PhysX/physx_manifest.json ({len(manifest['copy_files'])} files, {len(manifest['registries'])} registry entries).")
