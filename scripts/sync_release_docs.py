"""Synchronize OpenFrankenDriver v2 documentation and SVG badges from repository SSOT data.

Single Sources of Truth:
- `data/devices.json` -> GPU count & `docs/SUPPORTED_DEVICES.md`
- `data/games_showcase.json` -> showcase slide count
- `data/build_profile.json` -> `last_release` (`version`, `size_bytes`) & `nvpi.version`
- Optional build artifact / `--version` -> overrides `last_release` and updates SSOT when syncing
"""

import argparse
import json
import os
import re
import sys


REPO_DEFAULT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
VER_RX = r"(?<![0-9])\d{3}\.\d{2}(?:\.\d+)?(?![0-9])"


def _ru_plural(n, one, few, many):
    m100 = n % 100
    m10 = n % 10
    if 11 <= m100 <= 14:
        return many
    if m10 == 1:
        return one
    if 2 <= m10 <= 4:
        return few
    return many


def load_ssot(repo_dir, version=None, exe_path=None, size_bytes=None):
    """Load SSOT data from data/*.json and optional built installer binary."""
    with open(os.path.join(repo_dir, "data", "devices.json"), "r", encoding="utf-8") as f:
        dev_data = json.load(f)
    devices = dev_data.get("devices")
    if not isinstance(devices, list) or not devices:
        raise RuntimeError("data/devices.json missing non-empty 'devices' list")

    with open(os.path.join(repo_dir, "data", "games_showcase.json"), "r", encoding="utf-8") as f:
        slides = json.load(f)
    if not isinstance(slides, list):
        raise RuntimeError("data/games_showcase.json is not a JSON array")

    profile_path = os.path.join(repo_dir, "data", "build_profile.json")
    with open(profile_path, "r", encoding="utf-8") as f:
        profile = json.load(f)

    last_rel = profile.get("last_release", {})
    ver = (version or "").strip()
    if not ver and exe_path:
        m = re.search(rf"({VER_RX})(?=\.exe$|$)", os.path.basename(exe_path), re.I)
        if not m:
            m = re.search(rf"_({VER_RX})", os.path.basename(exe_path))
        if m:
            ver = m.group(1)
    if not ver:
        ver = str(last_rel.get("version", "")).strip()
    if not ver:
        readme_p = os.path.join(repo_dir, "README.md")
        if os.path.isfile(readme_p):
            with open(readme_p, "r", encoding="utf-8") as f:
                m = re.search(rf"OpenFrankenDriver_v2_Beta_({VER_RX})\.exe", f.read())
                if m:
                    ver = m.group(1)
    ver = ver or "621.40"

    resolved_exe = exe_path
    if not resolved_exe:
        cand = os.path.join(os.path.dirname(repo_dir), f"OpenFrankenDriver_v2_Beta_{ver}.exe")
        if os.path.isfile(cand):
            resolved_exe = cand

    if size_bytes is None and resolved_exe and os.path.isfile(resolved_exe):
        size_bytes = os.path.getsize(resolved_exe)
    if (size_bytes is None or size_bytes <= 0) and last_rel.get("size_bytes"):
        size_bytes = int(last_rel["size_bytes"])

    if size_bytes and size_bytes > 0:
        size_mib = round(size_bytes / (1024 * 1024))
        size_mb = round(size_bytes / 1_000_000)
    else:
        size_mib = 803
        size_mb = 842

    return {
        "version": ver,
        "gpu_count": len(devices),
        "other_gpu_count": max(0, len(devices) - 6),
        "devices": devices,
        "showcase_count": len(slides),
        "nvpi_version": profile.get("nvpi", {}).get("version", "3.0.2.1"),
        "size_bytes": size_bytes,
        "size_mib": size_mib,
        "size_mb": size_mb,
    }


def render_supported_devices_md(ssot):
    """Deterministically render docs/SUPPORTED_DEVICES.md from data/devices.json."""
    n = ssot["gpu_count"]
    word = _ru_plural(n, "модель / конфигурация", "модели / конфигурации", "моделей / конфигураций")
    lines = [
        f"# Поддерживаемые видеокарты ({n} {word})",
        "",
        f"В данном документе перечислены все {n} конфигураций видеокарт-мутантов (мобильные чипы NVIDIA на десктопных печатных платах с интерфейсом PCIe), поддерживаемых **OpenFrankenDriver**.",
        "",
        "Для всех перечисленных устройств драйвер автоматически применяет:",
        "- Привязку Hardware ID к WDDM-секциям (`17134` для Windows 10/11 и `26200` для Windows 11);",
        "- Аппаратный обход «Ошибки 43» (`RM1457588 = 1`);",
        "- Корректное отображение названия в Диспетчере устройств и утилитах мониторинга.",
        "",
        "| № | Аппаратный ID (Hardware ID) | Модель видеокарты |",
        "|:---:|:---|:---|",
    ]
    for idx, dev in enumerate(ssot["devices"], start=1):
        lines.append(f"| {idx} | `{dev['hwid']}` | **{dev['name']}** |")
    lines.extend(
        [
            "",
            "> Если вашей редкой модели нет в списке, вы можете добавить её Hardware ID в `data/devices.json` и собрать драйвер заново скриптом `scripts/build.py`.",
            "",
        ]
    )
    return "\n".join(lines)


def render_svg_assets(ssot):
    """Return mapping of relative SVG paths -> deterministic XML content."""
    ver = ssot["version"]
    mib = ssot["size_mib"]
    gpus = ssot["gpu_count"]

    btn_ru = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 406 48" width="406" height="48" role="img" aria-label="Скачать {ver} v2 Beta">\n'
        '  <rect width="406" height="48" fill="#0E1610" stroke="#2E4C34"/>\n'
        '  <rect width="5" height="48" fill="#76B900"/>\n'
        '  <g transform="translate(20,12)" fill="none" stroke="#A2FF38" stroke-width="2.2" stroke-linecap="square" stroke-linejoin="miter">\n'
        '    <path d="M12 3v12m0 0l-5-5m5 5l5-5"/><path d="M4 17v3h16v-3"/>\n'
        "  </g>\n"
        f'  <text x="58" y="30" font-family="Consolas, \'Cascadia Mono\', monospace" font-size="14" font-weight="700" fill="#E8F5E9">СКАЧАТЬ {ver} v2 BETA</text>\n'
        f'  <text x="386" y="30" text-anchor="end" font-family="Consolas, monospace" font-size="13" fill="#76B900">[{mib} МиБ]</text>\n'
        "</svg>"
    )

    btn_en = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 414 48" width="414" height="48" role="img" aria-label="Download {ver} v2 Beta">\n'
        '  <rect width="414" height="48" fill="#0E1610" stroke="#2E4C34"/>\n'
        '  <rect width="5" height="48" fill="#76B900"/>\n'
        '  <g transform="translate(20,12)" fill="none" stroke="#A2FF38" stroke-width="2.2" stroke-linecap="square" stroke-linejoin="miter">\n'
        '    <path d="M12 3v12m0 0l-5-5m5 5l5-5"/><path d="M4 17v3h16v-3"/>\n'
        "  </g>\n"
        f'  <text x="58" y="30" font-family="Consolas, \'Cascadia Mono\', monospace" font-size="14" font-weight="700" fill="#E8F5E9">DOWNLOAD {ver} v2 BETA</text>\n'
        f'  <text x="394" y="30" text-anchor="end" font-family="Consolas, monospace" font-size="13" fill="#76B900">[{mib} MiB]</text>\n'
        "</svg>"
    )

    kpi_ru = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 212 136" width="212" height="136" role="img" aria-label="~77–86с, ~{mib} МиБ, {gpus} GPU">'
        '<rect width="212" height="136" fill="#111B14"/>'
        '<rect width="5" height="136" fill="#76B900"/>'
        '<text x="18" y="32" font-family="Consolas, monospace" font-size="21" font-weight="700" fill="#B8FF44">~77–86s</text>'
        '<text x="18" y="48" font-family="Segoe UI, Arial, sans-serif" font-size="11.5" fill="#8EAD96">установка (~5–9с распаковка)</text>'
        f'<text x="18" y="78" font-family="Consolas, monospace" font-size="21" font-weight="700" fill="#F0F6FC">~{mib} МиБ</text>'
        '<text x="18" y="94" font-family="Segoe UI, Arial, sans-serif" font-size="11.5" fill="#8EAD96">монолитный Rust SFX</text>'
        f'<text x="18" y="122" font-family="Consolas, monospace" font-size="12.5" font-weight="700" fill="#B8FF44">{gpus} GPU • 0 TELEMETRY</text>'
        "</svg>"
    )

    kpi_en = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 212 136" width="212" height="136" role="img" aria-label="~77–86s, ~{mib} MiB, {gpus} GPU">'
        '<rect width="212" height="136" fill="#111B14"/>'
        '<rect width="5" height="136" fill="#76B900"/>'
        '<text x="18" y="32" font-family="Consolas, monospace" font-size="21" font-weight="700" fill="#B8FF44">~77–86s</text>'
        '<text x="18" y="48" font-family="Segoe UI, Arial, sans-serif" font-size="11.5" fill="#8EAD96">install (~5–9s sevenz-turbo)</text>'
        f'<text x="18" y="78" font-family="Consolas, monospace" font-size="21" font-weight="700" fill="#F0F6FC">~{mib} MiB</text>'
        '<text x="18" y="94" font-family="Segoe UI, Arial, sans-serif" font-size="11.5" fill="#8EAD96">monolithic Rust SFX</text>'
        f'<text x="18" y="122" font-family="Consolas, monospace" font-size="12.5" font-weight="700" fill="#B8FF44">{gpus} GPU • 0 TELEMETRY</text>'
        "</svg>"
    )

    return {
        os.path.join("assets", "btn_download_ru.svg"): btn_ru,
        os.path.join("assets", "btn_download_en.svg"): btn_en,
        os.path.join("assets", "kpi_v2_ru.svg"): kpi_ru,
        os.path.join("assets", "kpi_v2_en.svg"): kpi_en,
    }


def update_readme_text(text, ssot, is_ru):
    """Synchronize version, size, GPU/showcase counts, and workspace build command in README*.md."""
    ver = ssot["version"]
    mib = ssot["size_mib"]
    mb = ssot["size_mb"]
    gpus = ssot["gpu_count"]
    other = ssot["other_gpu_count"]
    sc = ssot["showcase_count"]
    nvpi = ssot["nvpi_version"]

    out = text
    out = re.sub(rf"NVIDIA-{VER_RX}%20WHQL", f"NVIDIA-{ver}%20WHQL", out)
    out = re.sub(rf"OpenFrankenDriver {VER_RX} v2 Beta", f"OpenFrankenDriver {ver} v2 Beta", out)
    out = re.sub(rf"OpenFrankenDriver_v2_Beta_{VER_RX}\.exe", f"OpenFrankenDriver_v2_Beta_{ver}.exe", out)

    if is_ru:
        other_w = _ru_plural(other, "конфигурация", "конфигурации", "конфигураций")
        out = re.sub(r"и ещё \d+ конфигураци(?:я|и|й)", f"и ещё {other} {other_w}", out)
        out = re.sub(r"\(Яндекс Диск, ~\d+ МиБ\)", f"(Яндекс Диск, ~{mib} МиБ)", out)
        out = re.sub(r"~\d+ МиБ / \d+ МБ", f"~{mib} МиБ / {mb} МБ", out)
        out = re.sub(r"alt=\"~77–86s, ~\d+ MiB, \d+ GPU\"", f"alt=\"~77–86s, ~{mib} MiB, {gpus} GPU\"", out)
        out = re.sub(r"\d+ карт \(RM1457588=1\), PhysX, HDAudio, NVPI, \d+ игр", f"{gpus} карт (RM1457588=1), PhysX, HDAudio, NVPI, {sc} игр", out)
        out = re.sub(r"\*\*\d+ конфигураций видеокарт-мутантов\*\*", f"**{gpus} конфигураций видеокарт-мутантов**", out)
    else:
        out = re.sub(r"and \d+ other AD106/GA104/GA106/TU106 configurations", f"and {other} other AD106/GA104/GA106/TU106 configurations", out)
        out = re.sub(r"\(Yandex Disk, ~\d+ MiB\)", f"(Yandex Disk, ~{mib} MiB)", out)
        out = re.sub(r"~\d+ MiB / \d+ MB", f"~{mib} MiB / {mb} MB", out)
        out = re.sub(r"alt=\"~77–86s, ~\d+ MiB, \d+ GPU\"", f"alt=\"~77–86s, ~{mib} MiB, {gpus} GPU\"", out)
        out = re.sub(r"\d+ GPUs \(RM1457588=1\), PhysX, HDAudio, NVPI, \d+ games", f"{gpus} GPUs (RM1457588=1), PhysX, HDAudio, NVPI, {sc} games", out)
        out = re.sub(r"\*\*\d+ mutant GPU entries\*\*", f"**{gpus} mutant GPU entries**", out)
        out = re.sub(r"the \d+-game showcase", f"the {sc}-game showcase", out)

    out = re.sub(r"NVIDIA Profile Inspector v\d+(?:\.\d+)+", f"NVIDIA Profile Inspector v{nvpi}", out)
    out = re.sub(
        r"   cargo build --release --manifest-path src/setup_rust/Cargo\.toml\r?\n   cargo build --release --manifest-path src/sfx_rust/Cargo\.toml",
        "   cargo build --release --manifest-path src/Cargo.toml -p open_franken_setup -p open_franken_sfx",
        out,
    )
    return out


def _normalize_eol(new_text, orig_text):
    if "\r\n" in orig_text:
        return new_text.replace("\r\n", "\n").replace("\n", "\r\n")
    return new_text.replace("\r\n", "\n")


def _update_profile_last_release(repo_dir, ssot, check=False):
    profile_path = os.path.join(repo_dir, "data", "build_profile.json")
    if not os.path.isfile(profile_path) or not ssot.get("size_bytes"):
        return False
    with open(profile_path, "r", encoding="utf-8") as f:
        profile = json.load(f)
    desired = {"version": ssot["version"], "size_bytes": int(ssot["size_bytes"])}
    if profile.get("last_release") == desired:
        return False
    if not check:
        profile["last_release"] = desired
        with open(profile_path, "w", encoding="utf-8", newline="\n") as f:
            json.dump(profile, f, indent=2)
            f.write("\n")
    return True


def sync_all(repo_dir=REPO_DEFAULT, version=None, exe_path=None, size_bytes=None, check=False):
    """Synchronize (or check) all generated docs and SVG assets; returns list of changed relpaths."""
    ssot = load_ssot(repo_dir, version=version, exe_path=exe_path, size_bytes=size_bytes)
    targets = {
        os.path.join("docs", "SUPPORTED_DEVICES.md"): render_supported_devices_md(ssot),
        **render_svg_assets(ssot),
    }
    for name, is_ru in (("README.md", True), ("README_EN.md", False)):
        p = os.path.join(repo_dir, name)
        if os.path.isfile(p):
            with open(p, "r", encoding="utf-8") as f:
                orig = f.read()
            targets[name] = update_readme_text(orig, ssot, is_ru=is_ru)

    changed = []
    for rel, desired in targets.items():
        full = os.path.join(repo_dir, rel)
        orig = ""
        if os.path.isfile(full):
            with open(full, "r", encoding="utf-8") as f:
                orig = f.read()
        desired_eol = _normalize_eol(desired, orig) if orig else desired
        if orig != desired_eol:
            changed.append(rel)
            if not check:
                os.makedirs(os.path.dirname(full), exist_ok=True)
                with open(full, "w", encoding="utf-8", newline="") as f:
                    f.write(desired_eol)

    if exe_path or size_bytes:
        if _update_profile_last_release(repo_dir, ssot, check=check):
            changed.append(os.path.join("data", "build_profile.json"))

    return changed, ssot


def main():
    parser = argparse.ArgumentParser(description="Sync docs/SUPPORTED_DEVICES.md, README*.md, and SVG assets from SSOT data")
    parser.add_argument("--repo", default=REPO_DEFAULT, help="Repository root path")
    parser.add_argument("--version", default=None, help="Driver version string (e.g. 621.40)")
    parser.add_argument("--exe", default=None, help="Built monolithic installer .exe to measure exact size")
    parser.add_argument("--check", action="store_true", help="Check only; exit 1 if any doc or SVG is out of sync")
    args = parser.parse_args()

    changed, ssot = sync_all(args.repo, version=args.version, exe_path=args.exe, check=args.check)
    summary = f"ver={ssot['version']}, gpus={ssot['gpu_count']}, size={ssot['size_mib']} MiB / {ssot['size_mb']} MB, slides={ssot['showcase_count']}"
    if args.check:
        if changed:
            print(f"[!] Out of sync ({summary}): {changed}")
            sys.exit(1)
        print(f"[+] Release docs & SVGs are in sync ({summary}).")
        return
    if changed:
        print(f"[+] Synchronized {len(changed)} file(s) ({summary}): {changed}")
    else:
        print(f"[+] Release docs & SVGs already up to date ({summary}).")


if __name__ == "__main__":
    main()
