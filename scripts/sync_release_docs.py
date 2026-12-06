"""Synchronize OpenFrankenDriver v2 documentation and SVG badges from repository SSOT data.

Single Sources of Truth:
- `data/devices.json` -> GPU count & `docs/SUPPORTED_DEVICES.md`
- `data/games_showcase.json` -> showcase slide count
- `data/build_profile.json` -> `nvpi.version` (static build rules only, never mutated)
- Optional build artifact / `--version` -> overrides version and size when explicitly syncing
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
    """Load SSOT data from data/*.json and optional explicit built installer binary."""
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

    ver = (version or "").strip()
    if not ver and exe_path:
        m = re.search(rf"({VER_RX})(?=\.exe$|$)", os.path.basename(exe_path), re.I)
        if not m:
            m = re.search(rf"_({VER_RX})", os.path.basename(exe_path))
        if m:
            ver = m.group(1)
    if not ver:
        rel_json = f"{os.path.abspath(exe_path)}.release.json" if exe_path else None
        if rel_json and os.path.isfile(rel_json):
            with open(rel_json, "r", encoding="utf-8") as rf:
                rdata = json.load(rf)
            ver = str(rdata.get("version", "")).strip()
            if size_bytes is None:
                size_bytes = rdata.get("size_bytes")
    if not ver:
        readme_p = os.path.join(repo_dir, "README.md")
        if os.path.isfile(readme_p):
            with open(readme_p, "r", encoding="utf-8") as f:
                m = re.search(rf"OpenFrankenDriver_v2_Beta_({VER_RX})\.exe", f.read())
                if m:
                    ver = m.group(1)
    if not ver:
        raise RuntimeError("Unable to determine release version from --version, --exe, .release.json, or README.md")

    if size_bytes is None and exe_path and os.path.isfile(exe_path):
        size_bytes = os.path.getsize(exe_path)
    if (size_bytes is None or size_bytes <= 0) and exe_path:
        rel_json = f"{os.path.abspath(exe_path)}.release.json"
        if os.path.isfile(rel_json):
            with open(rel_json, "r", encoding="utf-8") as rf:
                size_bytes = json.load(rf).get("size_bytes")

    if size_bytes and size_bytes > 0:
        size_mib = round(size_bytes / (1024 * 1024))
        size_mb = round(size_bytes / 1_000_000)
    else:
        readme_p = os.path.join(repo_dir, "README.md")
        size_mib = None
        size_mb = None
        if os.path.isfile(readme_p):
            with open(readme_p, "r", encoding="utf-8") as f:
                m_sz = re.search(r"~(\d+)\s+МиБ\s*/\s*(\d+)\s+МБ", f.read())
                if m_sz:
                    size_mib = int(m_sz.group(1))
                    size_mb = int(m_sz.group(2))
        if size_mib is None or size_mb is None:
            raise RuntimeError("Unable to determine installer size from --exe, .release.json, or README.md")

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


def _render_download_btn_svg(width, bg, stroke, bar, icon_stroke, text_fill, tag_fill, aria, left_text, right_text, right_size):
    right_x = width - 20
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {width} 48" width="{width}" height="48" role="img" aria-label="{aria}">\n'
        f'  <rect width="{width}" height="48" fill="{bg}" stroke="{stroke}"/>\n'
        f'  <rect width="5" height="48" fill="{bar}"/>\n'
        f'  <g transform="translate(20,12)" fill="none" stroke="{icon_stroke}" stroke-width="2.2" stroke-linecap="square" stroke-linejoin="miter">\n'
        '    <path d="M12 3v12m0 0l-5-5m5 5l5-5"/><path d="M4 17v3h16v-3"/>\n'
        "  </g>\n"
        f'  <text x="58" y="30" font-family="Consolas, \'Cascadia Mono\', monospace" font-size="14" font-weight="700" fill="{text_fill}">{left_text}</text>\n'
        f'  <text x="{right_x}" y="30" text-anchor="end" font-family="Consolas, monospace" font-size="{right_size}" fill="{tag_fill}">{right_text}</text>\n'
        "</svg>"
    )


def _render_kpi_svg(aria, line1_sub, size_unit, line2_sub, mib, gpus):
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 212 136" width="212" height="136" role="img" aria-label="{aria}">'
        '<rect width="212" height="136" fill="#111B14"/>'
        '<rect width="5" height="136" fill="#76B900"/>'
        '<text x="18" y="32" font-family="Consolas, monospace" font-size="21" font-weight="700" fill="#B8FF44">~75–85s</text>'
        f'<text x="18" y="48" font-family="Segoe UI, Arial, sans-serif" font-size="11.5" fill="#8EAD96">{line1_sub}</text>'
        f'<text x="18" y="78" font-family="Consolas, monospace" font-size="21" font-weight="700" fill="#F0F6FC">~{mib} {size_unit}</text>'
        f'<text x="18" y="94" font-family="Segoe UI, Arial, sans-serif" font-size="11.5" fill="#8EAD96">{line2_sub}</text>'
        f'<text x="18" y="122" font-family="Consolas, monospace" font-size="12.5" font-weight="700" fill="#B8FF44">{gpus} GPU • 0 TELEMETRY</text>'
        "</svg>"
    )


def render_svg_assets(ssot):
    """Return mapping of relative SVG paths -> deterministic XML content."""
    ver = ssot["version"]
    mib = ssot["size_mib"]
    gpus = ssot["gpu_count"]

    btn_ru = _render_download_btn_svg(
        406, "#0D1215", "#243038", "#445A4A", "#6D8A73", "#A5B4AB", "#5E7A65",
        f"Скачать {ver} v2 Beta", f"СКАЧАТЬ {ver} v2 BETA", f"[{mib} МиБ]", 13,
    )
    btn_en = _render_download_btn_svg(
        414, "#0D1215", "#243038", "#445A4A", "#6D8A73", "#A5B4AB", "#5E7A65",
        f"Download {ver} v2 Beta", f"DOWNLOAD {ver} v2 BETA", f"[{mib} MiB]", 13,
    )
    kpi_ru = _render_kpi_svg(f"~75–85с, ~{mib} МиБ, {gpus} GPU", "установка (~2.5с, < 50мс старт)", "МиБ", "единый Rust OFB1", mib, gpus)
    kpi_en = _render_kpi_svg(f"~75–85s, ~{mib} MiB, {gpus} GPU", "install (~2.5s, < 50ms launch)", "MiB", "unified Rust OFB1", mib, gpus)

    return {
        os.path.join("assets", "btn_download_ru.svg"): btn_ru,
        os.path.join("assets", "btn_download_en.svg"): btn_en,
        os.path.join("assets", "kpi_v2_ru.svg"): kpi_ru,
        os.path.join("assets", "kpi_v2_en.svg"): kpi_en,
    }


def render_v1_svg_assets(driver_ver, release_ver, mib):
    """Render v1 Stable download SVG buttons for RU and EN READMEs."""
    rver = release_ver if release_ver.startswith("v") else f"v{release_ver}"
    btn_v1_ru = _render_download_btn_svg(
        406, "#0E1610", "#2E4C34", "#76B900", "#A2FF38", "#E8F5E9", "#76B900",
        f"Скачать {driver_ver} WHQL {rver} Stable (NVI2)", f"СКАЧАТЬ {driver_ver} {rver}", f"[v1 STABLE • {mib} МиБ]", 12,
    )
    btn_v1_en = _render_download_btn_svg(
        414, "#0E1610", "#2E4C34", "#76B900", "#A2FF38", "#E8F5E9", "#76B900",
        f"Download {driver_ver} WHQL {rver} Stable (NVI2)", f"DOWNLOAD {driver_ver} {rver}", f"[v1 STABLE • {mib} MiB]", 12,
    )
    return {
        os.path.join("assets", "btn_download_v1_ru.svg"): btn_v1_ru,
        os.path.join("assets", "btn_download_v1_en.svg"): btn_v1_en,
    }


def _read_current_v1_info(repo_dir):
    """Extract existing v1 driver_ver, release_ver, and size_mib from btn_download_v1_ru.svg."""
    dver, rver, mib = "621.47", "v1.1.1", 819
    p = os.path.join(repo_dir, "assets", "btn_download_v1_ru.svg")
    if os.path.isfile(p):
        with open(p, "r", encoding="utf-8") as f:
            txt = f.read()
        m_txt = re.search(rf"СКАЧАТЬ\s+({VER_RX})\s+(v\d+(?:\.\d+)+)", txt)
        if m_txt:
            dver, rver = m_txt.group(1), m_txt.group(2)
        m_sz = re.search(r"(\d+)\s+МиБ\]", txt)
        if m_sz:
            mib = int(m_sz.group(1))
    return dver, rver, mib


def _update_readme_v1_block(text, is_ru, driver_ver=None, release_ver=None, v1_url=None):
    """Update only the v1 Stable download link/alt in README*.md without touching v2."""
    out = text
    if v1_url:
        clean_url = v1_url.strip()
        out = re.sub(
            r'(<a href=")https?://[^"]+?("><img src="assets/btn_download_v1_(?:ru|en)\.svg")',
            rf"\g<1>{clean_url}\g<2>",
            out,
        )
    if driver_ver or release_ver:
        m_cur = re.search(
            r'<img src="assets/btn_download_v1_(?:ru|en)\.svg" alt="(?:Скачать|Download) OpenFrankenDriver '
            rf'({VER_RX}) WHQL \((v\d+(?:\.\d+)+)\)[^"]*"',
            out,
        )
        dver = driver_ver or (m_cur.group(1) if m_cur else "621.47")
        rver_raw = release_ver or (m_cur.group(2) if m_cur else "v1.1.1")
        rver = rver_raw if rver_raw.startswith("v") else f"v{rver_raw}"
        alt_txt = (
            f"Скачать OpenFrankenDriver {dver} WHQL ({rver} Stable) — Яндекс.Диск"
            if is_ru
            else f"Download OpenFrankenDriver {dver} WHQL ({rver} Stable) — Yandex Disk"
        )
        out = re.sub(
            r'(<img src="assets/btn_download_v1_(?:ru|en)\.svg" alt=")[^"]*(")',
            rf"\g<1>{alt_txt}\g<2>",
            out,
        )
    return out


def _render_gpu_list_html(devices, is_ru):
    """Render concise grouped list of unique supported GPU models from SSOT devices list."""
    seen = []
    for dev in devices:
        raw = str(dev.get("name", "")).strip()
        short = re.sub(r"\s+Generation Laptop GPU$", "", raw)
        short = re.sub(r"\s+Laptop GPU$", "", short)
        short = re.sub(r"^NVIDIA\s+(?:GeForce\s+)?", "", short).strip()
        if short and short not in seen:
            seen.append(short)

    rtx50 = sorted([n for n in seen if re.match(r"^RTX 50\d{2}", n) and "Ada" not in n], reverse=True)
    rtx40 = sorted([n for n in seen if re.match(r"^RTX 40\d{2}", n) and "Ada" not in n], reverse=True)
    rtx30 = sorted(
        [n for n in seen if re.match(r"^RTX 30\d{2}", n) and "Ada" not in n],
        key=lambda s: (int(re.search(r"30(\d{2})", s).group(1)), "SUPER" in s or "Ti" in s),
        reverse=True,
    )
    rtx20_gtx = sorted(
        [n for n in seen if re.match(r"^(?:RTX 20\d{2}|GTX 16\d{2})", n) and "Ada" not in n],
        key=lambda s: (
            2 if s.startswith("RTX") else 1,
            int(re.search(r"(\d{4})", s).group(1)),
            "Super" in s,
            "m" not in s.lower(),
        ),
        reverse=True,
    )
    pro_bl = [n for n in seen if "Blackwell" in n]
    ada_ws = sorted([n for n in seen if re.match(r"^RTX \d{4} Ada$", n)], reverse=True)
    a_ws = sorted([n for n in seen if re.match(r"^RTX A\d{4}", n)], reverse=True)
    quadro = [n for n in seen if n.startswith("Quadro ")]
    used = set(rtx50 + rtx40 + rtx30 + rtx20_gtx + pro_bl + ada_ws + a_ws + quadro)
    other = [n for n in seen if n not in used]

    def _strip_group(items, prefix):
        out = []
        for idx, name in enumerate(items):
            if idx == 0:
                out.append(name)
            elif name.startswith(prefix):
                out.append(name[len(prefix):])
            else:
                out.append(name)
        return " / ".join(out)

    line1_parts = []
    if rtx50:
        line1_parts.append(f"**{_strip_group(rtx50, 'RTX ')}**")
    if rtx40:
        line1_parts.append(f"**{_strip_group(rtx40, 'RTX ')}**")
    if rtx30:
        line1_parts.append(f"**{_strip_group(rtx30, 'RTX ')}**")

    rtx20_only = [n for n in rtx20_gtx if n.startswith("RTX 20")]
    gtx16_only = [n for n in rtx20_gtx if n.startswith("GTX 16")]
    line2_parts = []
    if rtx20_only:
        line2_parts.append(f"**{_strip_group(rtx20_only, 'RTX ')}**")
    if gtx16_only:
        line2_parts.append(f"**{' / '.join(gtx16_only)}**")

    line3_parts = []
    if pro_bl:
        line3_parts.append(f"**{' / '.join(pro_bl)}**")
    if ada_ws:
        ada_nums = [re.sub(r"^RTX\s+|\s+Ada$", "", n) for n in ada_ws]
        line3_parts.append(f"**RTX {' / '.join(ada_nums)} Ada**")
    if a_ws:
        line3_parts.append(f"**{_strip_group(a_ws, 'RTX ')}**")
    if quadro:
        line3_parts.append(f"**{' / '.join(quadro)}**")
    if other:
        line3_parts.append(f"**{' / '.join(other)}**")

    lines = [" · ".join(p) for p in (line1_parts, line2_parts, line3_parts) if p]
    n = len(devices)
    if is_ru:
        w = _ru_plural(n, "конфигурация", "конфигурации", "конфигураций")
        hdr = f"Поддерживается **{n} {w}** ([таблица Hardware ID](docs/SUPPORTED_DEVICES.md)):"
    else:
        w = "configuration" if n == 1 else "configurations"
        hdr = f"Supports **{n} {w}** ([Hardware ID table](docs/SUPPORTED_DEVICES.md)):"
    body = "<br>".join(lines)
    return f"<sub>*{hdr}*<br>{body}</sub>"


def _replace_marker(text, marker_name, value, fallback_rx=None):
    """Replace content inside `<!--OFD:NAME-->...<!--/OFD:NAME-->` markers (with optional regex fallback)."""
    pattern = re.compile(rf"(<!--OFD:{re.escape(marker_name)}-->).*?(<!--/OFD:{re.escape(marker_name)}-->)", re.DOTALL)
    if pattern.search(text):
        return pattern.sub(rf"\g<1>{value}\g<2>", text)
    if fallback_rx is not None:
        return re.sub(fallback_rx, value, text)
    return text


def update_readme_text(text, ssot, is_ru, download_url=None):
    """Synchronize version, size, optional v2 download URL, GPU/showcase counts in README*.md."""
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
        out = _replace_marker(out, "OTHER_GPUS", f"и ещё {other} {other_w}", r"и ещё \d+ конфигураци(?:я|и|й)")
        if ssot.get("devices"):
            out = _replace_marker(out, "GPU_LIST_RU", _render_gpu_list_html(ssot["devices"], is_ru=True))
        out = re.sub(r"\((?:Google Drive|Яндекс Диск), ~\d+ МиБ\)", f"(Google Drive, ~{mib} МиБ)", out)
        out = re.sub(r"~\d+ МиБ / \d+ МБ", f"~{mib} МиБ / {mb} МБ", out)
        out = re.sub(r'alt="~(?:77–86|75–85)[sс], ~\d+ (?:MiB|МиБ), \d+ GPU"', f'alt="~75–85s, ~{mib} MiB, {gpus} GPU"', out)
        if "<!--OFD:KPI_LINE_RU-->" in out:
            out = _replace_marker(
                out,
                "KPI_LINE_RU",
                f"{gpus} карт (RM1457588=1), PhysX, HDAudio, NVPI",
            )
        out = _replace_marker(
            out,
            "MUTANT_GPUS_RU",
            f"**{gpus} конфигураций видеокарт-мутантов**",
            r"\*\*\d+ конфигураций видеокарт-мутантов\*\*",
        )
    else:
        out = _replace_marker(
            out,
            "OTHER_GPUS",
            f"and {other} other",
            r"and \d+ other",
        )
        if ssot.get("devices"):
            out = _replace_marker(out, "GPU_LIST_EN", _render_gpu_list_html(ssot["devices"], is_ru=False))
        out = re.sub(r"\((?:Google Drive|Yandex Disk), ~\d+ MiB\)", f"(Google Drive, ~{mib} MiB)", out)
        out = re.sub(r"~\d+ MiB / \d+ MB", f"~{mib} MiB / {mb} MB", out)
        out = re.sub(r'alt="~(?:77–86|75–85)[sс], ~\d+ (?:MiB|МиБ), \d+ GPU"', f'alt="~75–85s, ~{mib} MiB, {gpus} GPU"', out)
        if "<!--OFD:KPI_LINE_EN-->" in out:
            out = _replace_marker(
                out,
                "KPI_LINE_EN",
                f"{gpus} GPUs (RM1457588=1), PhysX, HDAudio, NVPI",
            )
        out = _replace_marker(
            out,
            "MUTANT_GPUS_EN",
            f"**{gpus} mutant GPU entries**",
            r"\*\*\d+ mutant GPU entries\*\*",
        )

    out = _replace_marker(out, "SC_COUNT", f"{sc}")
    out = re.sub(r"NVIDIA Profile Inspector v\d+(?:\.\d+)+", f"NVIDIA Profile Inspector v{nvpi}", out)
    if download_url:
        clean_url = download_url.strip()
        out = re.sub(
            r'(<a href=")https?://[^"]+?("><img src="assets/btn_download_(?:ru|en)\.svg")',
            rf"\g<1>{clean_url}\g<2>",
            out,
        )
        out = re.sub(
            r'(\[(?:Google Drive|Яндекс Диск|Yandex Disk|Скачать|Download) \([^\]]+\)\]\()https?://[^)]+?(\))',
            rf"\g<1>{clean_url}\g<2>",
            out,
        )
    return out


def render_release_notes_md(payload, download_url=None):
    """Render ready-to-edit RU/EN GitHub Release notes from `.release.json` payload (UI changes near end)."""
    ver = payload.get("version", "")
    exe_name = payload.get("exe_name", f"OpenFrankenDriver_v2_Beta_{ver}.exe")
    size_bytes = int(payload.get("size_bytes", 0) or 0)
    size_mib = round(size_bytes / (1024 * 1024)) if size_bytes else "?"
    sha256 = payload.get("sha256", "")
    gpus = payload.get("mutant_gpu_count", 70)
    cv = payload.get("component_versions", {})
    dl_line_ru = f"- **Скачать (`{exe_name}`):** {download_url}\n" if download_url else ""
    dl_line_en = f"- **Download (`{exe_name}`):** {download_url}\n" if download_url else ""
    return (
        f"# OpenFrankenDriver {ver} v2 Beta\n\n"
        f"## 🇷🇺 Русский\n\n"
        f"### Установка, совместимость, стабильность и откаты\n"
        f"- Базовый драйвер: **NVIDIA {ver} WHQL** (`{gpus}` конфигураций видеокарт-мутантов, `RM1457588=1`).\n"
        f"- *(Добавьте сюда ключевые фиксы установки, совместимости и откатов)*\n\n"
        f"### CLI и сборочный пайплайн\n"
        f"- *(Добавьте сюда изменения CLI / `build.py` / `release.py` / `smoke_check`)*\n\n"
        f"### UI и графические изменения\n"
        f"- *(Изменения интерфейса и визуальной части — ближе к концу описания)*\n\n"
        f"### Состав и контрольная сумма\n"
        f"{dl_line_ru}"
        f"- Компоненты: Display `{cv.get('display', ver)}` · PhysX `{cv.get('physx', '')}` · "
        f"HD Audio `{cv.get('hdaudio', '')}` · VC++ `{cv.get('vcpp', '')}` · NVPI `{cv.get('nvpi', '')}`\n"
        f"- Размер: **~{size_mib} МиБ** (`{size_bytes}` байт)\n"
        f"- SHA-256: `{sha256}`\n\n"
        f"---\n\n"
        f"## 🇬🇧 English\n\n"
        f"### Installation, Compatibility, Stability & Rollback\n"
        f"- Base driver: **NVIDIA {ver} WHQL** (`{gpus}` mutant GPU entries, `RM1457588=1`).\n"
        f"- *(Add key install, compatibility, and rollback fixes here)*\n\n"
        f"### CLI & Build Pipeline\n"
        f"- *(Add CLI / `build.py` / `release.py` / `smoke_check` changes here)*\n\n"
        f"### UI & Graphics Changes\n"
        f"- *(UI & visual changes go near the end)*\n\n"
        f"### Package Details & Checksum\n"
        f"{dl_line_en}"
        f"- Components: Display `{cv.get('display', ver)}` · PhysX `{cv.get('physx', '')}` · "
        f"HD Audio `{cv.get('hdaudio', '')}` · VC++ `{cv.get('vcpp', '')}` · NVPI `{cv.get('nvpi', '')}`\n"
        f"- Size: **~{size_mib} MiB** (`{size_bytes}` bytes)\n"
        f"- SHA-256: `{sha256}`\n"
    )


def _normalize_eol(new_text, orig_text):
    if "\r\n" in orig_text:
        return new_text.replace("\r\n", "\n").replace("\n", "\r\n")
    return new_text.replace("\r\n", "\n")


def sync_all(
    repo_dir=REPO_DEFAULT,
    version=None,
    exe_path=None,
    size_bytes=None,
    download_url=None,
    v1_driver_ver=None,
    v1_ver=None,
    v1_mib=None,
    v1_url=None,
    check=False,
):
    """Synchronize (or check) all generated docs and SVG assets; returns list of changed relpaths."""
    ssot = load_ssot(repo_dir, version=version, exe_path=exe_path, size_bytes=size_bytes)
    targets = {
        os.path.join("docs", "SUPPORTED_DEVICES.md"): render_supported_devices_md(ssot),
        **render_svg_assets(ssot),
    }
    has_v1_updates = any(x is not None for x in (v1_driver_ver, v1_ver, v1_mib, v1_url))
    if v1_driver_ver or v1_ver or v1_mib is not None:
        v1_dver, v1_rver, v1_cur_mib = _read_current_v1_info(repo_dir)
        targets.update(
            render_v1_svg_assets(
                v1_driver_ver or v1_dver,
                v1_ver or v1_rver,
                v1_mib if v1_mib is not None else v1_cur_mib,
            )
        )
    for name, is_ru in (("README.md", True), ("README_EN.md", False)):
        p = os.path.join(repo_dir, name)
        if os.path.isfile(p):
            with open(p, "r", encoding="utf-8") as f:
                orig = f.read()
            updated = update_readme_text(orig, ssot, is_ru=is_ru, download_url=download_url)
            if has_v1_updates:
                updated = _update_readme_v1_block(
                    updated,
                    is_ru=is_ru,
                    driver_ver=v1_driver_ver,
                    release_ver=v1_ver,
                    v1_url=v1_url,
                )
            targets[name] = updated

    for hero_rel, hero_pat, hero_rep in (
        (os.path.join("assets", "hero_benefits_ru.svg"), r">\d+\s+карт-мутантов работают</text>", f">{ssot['gpu_count']} карт-мутантов работают</text>"),
        (os.path.join("assets", "hero_benefits_en.svg"), r">\d+\s+mutant GPUs work out of</text>", f">{ssot['gpu_count']} mutant GPUs work out of</text>"),
    ):
        hero_full = os.path.join(repo_dir, hero_rel)
        if os.path.isfile(hero_full):
            with open(hero_full, "r", encoding="utf-8") as hf:
                h_orig = hf.read()
            h_new = re.sub(hero_pat, hero_rep, h_orig)
            if h_new != h_orig:
                targets[hero_rel] = h_new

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
                parent_dir = os.path.dirname(full)
                if parent_dir:
                    os.makedirs(parent_dir, exist_ok=True)
                with open(full, "w", encoding="utf-8", newline="") as f:
                    f.write(desired_eol)

    return changed, ssot


def main():
    parser = argparse.ArgumentParser(description="Sync docs/SUPPORTED_DEVICES.md, README*.md, and SVG assets from SSOT data")
    parser.add_argument("--repo", default=REPO_DEFAULT, help="Repository root path")
    parser.add_argument("--version", default=None, help="Driver version string (e.g. 621.40)")
    parser.add_argument("--exe", default=None, help="Built monolithic installer .exe to measure exact size")
    parser.add_argument("--download-url", default=None, help="Updated Yandex Disk URL for v2 README download links")
    parser.add_argument("--v1-driver-ver", default=None, help="Updated v1 NVIDIA driver version (e.g. 625.14)")
    parser.add_argument("--v1-ver", default=None, help="Updated v1 release tag (e.g. v1.1.2)")
    parser.add_argument("--v1-mib", type=int, default=None, help="Updated v1 package size in MiB")
    parser.add_argument("--v1-url", default=None, help="Updated Yandex Disk URL for v1 Stable download links")
    parser.add_argument("--check", action="store_true", help="Check only; exit 1 if any doc or SVG is out of sync")
    args = parser.parse_args()

    changed, ssot = sync_all(
        args.repo,
        version=args.version,
        exe_path=args.exe,
        download_url=args.download_url,
        v1_driver_ver=args.v1_driver_ver,
        v1_ver=args.v1_ver,
        v1_mib=args.v1_mib,
        v1_url=args.v1_url,
        check=args.check,
    )
    summary = f"ver={ssot['version']}, gpus={ssot['gpu_count']}, size={ssot['size_mib']} MiB / {ssot['size_mb']} MB, slides={ssot['showcase_count']}"
    if args.check:
        if changed:
            print(f"[!] Out of sync ({summary}): {changed}")
            sys.exit(1)
        print(f"[+] Release docs & SVGs are in sync ({summary}).")
        return
    if changed:
        print(f"[+] Synchronized {len(changed)} file(s) ({summary}): {changed}")
        if (args.version or args.exe) and not args.download_url:
            print("[!] REMINDER: v2 download URL in README*.md was not changed — pass --download-url <url> or update links after upload.")
    else:
        print(f"[+] Release docs & SVGs already up to date ({summary}).")


if __name__ == "__main__":
    main()
