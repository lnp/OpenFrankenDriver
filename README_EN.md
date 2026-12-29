<div align="center">

<a href="https://github.com/lnp/OpenFrankenDriver"><img src="assets/header.svg" alt="OpenFrankenDriver" width="100%"></a>

[![Русский](https://img.shields.io/badge/Язык-Русский-1f883d?style=for-the-badge)](README.md)
[![English](https://img.shields.io/badge/Language-English-0969da?style=for-the-badge)](#)

<br>

**NVIDIA WHQL driver package with an open-source Rust installer for mutant GPUs**

</div>

<!--OFD:GPU_LIST_EN-->
| Subclass | Supported Models (70 configurations · [HWID table](docs/SUPPORTED_DEVICES.md)) |
| :--- | :--- |
| **— RTX 50 (Blackwell)** | RTX 5090m, RTX 5080m, RTX 5060m |
| **— RTX 40 (Ada)** | RTX 4090m, RTX 4080m, RTX 4070m, RTX 4060m, RTX 4050m |
| **— RTX 30 (Ampere)** | RTX 3080m Ti, RTX 3080m, RTX 3070m Ti, RTX 3070m, RTX 3060 SUPER, RTX 3060m, RTX 3050m Ti, RTX 3050m |
| **— RTX 20 / GTX 16 (Turing)** | RTX 2080 Super, RTX 2080m Super, RTX 2080, RTX 2080m, RTX 2070 Super, RTX 2070, RTX 2070m, RTX 2060, RTX 2050, GTX 1660m Ti |
| **— Workstation / PRO** | RTX PRO 5000 Blackwell, RTX 5000 / 4000 / 3500 / 2000 Ada, RTX A5500m, A5000m, A4500m, A4000m, A3000, A2000m, A1000m, Quadro RTX 3000 |
<!--/OFD:GPU_LIST_EN-->

<div align="center">

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![NVIDIA Driver Version](https://img.shields.io/badge/NVIDIA-621.47%20WHQL-76B900?logo=nvidia)](https://www.nvidia.com)
[![Anti-Cheat Ready](https://img.shields.io/badge/Anti--Cheat-EAC%20%7C%20BattlEye%20%7C%20Vanguard%20%7C%20VAC-success)](docs/ARCHITECTURE.md)
[![Platform](https://img.shields.io/badge/Windows-10%20%7C%2011%20(64--bit)-0078D6?logo=windows)](docs/SUPPORTED_DEVICES.md)
[![Linux](https://img.shields.io/badge/Linux-Ubuntu%2026.10%2B-E95420?logo=ubuntu&logoColor=white)](#linux)

<br>

<a href="https://disk.yandex.ru/d/lODLNMvupoOqmw"><img src="assets/btn_download_v202_en.svg" alt="Download OpenFrankenDriver 621.47 v2 (Yandex Disk, ~876 MiB)" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://boosty.to/defrag"><img src="assets/btn_boosty_v3_half.svg" alt="Support on Boosty" height="48"></a><a href="https://yoomoney.ru/to/410012971644163"><img src="assets/btn_yoomoney_v3_en_half.svg" alt="Donate via YooMoney (410012971644163)" height="48"></a>
<br>
<a href="https://disk.yandex.ru/d/Tr1OtMxW69En1Q"><img src="assets/btn_download_v1_en.svg" alt="Download OpenFrankenDriver 621.47 WHQL (v1.1.1 Stable) — Yandex Disk" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://github.com/lnp/openfrankendriver_v1"><img src="assets/btn_github_v1_flat.svg" alt="OpenFrankenDriver v1 (621.47 WHQL, NVI2) on GitHub" height="48"></a>
<br>
<sub><em><b>v2</b> — primary fast native Rust installer &nbsp;•&nbsp; <b>v1</b> — classic legacy NVI2 installer</em></sub>

<br><br>

[**Key Advantages**](#openfrankendriver-v2--engineering-blueprint) • [**Quick Install**](#quick-install) • [**Linux / Ubuntu**](#linux) • [**Releases & Changelog**](https://github.com/lnp/OpenFrankenDriver/releases) • [**Build From Source**](#how-to-build-from-official-nvidia-drivers) • [**Supported GPUs**](docs/SUPPORTED_DEVICES.md) • [**Architecture**](docs/ARCHITECTURE.md) • [**NVI2 Reversing**](docs/INSTALLER_REVERSE_ENGINEERING.md) • [**Troubleshooting**](docs/TROUBLESHOOTING.md)

</div>

---

<a id="openfrankendriver-v2--engineering-blueprint"></a>

<p align="center">
  <img src="assets/hero_benefits_v21_en.svg" alt="OpenFrankenDriver v2 — 6 Key Advantages" width="100%">
</p>

### Why We Replaced NVIDIA's Official Installer (`NVI2`)

NVIDIA's stock installer carries a 2000s-era COM legacy stack bundled with modern telemetry bloat. Every installation suffers from:

- **1.5–3 minutes wasted before setup even starts:** Its 32-bit x86 COM engine (`NVI2.DLL`, `NVI2UI.DLL`) parses all **43 `.inf` files** single-threaded (>50 MB total, including the 14.8 MB laptop `nvlti.inf`), evaluates the `.nvi` dependency graph, and populates `Installer2` cache before invoking PnP. Total install time reaches **~4–5 minutes**.
- **Embedded Internet Explorer (`MSHTML`) UI:** `NVI2UI.DLL` hosts `AtlAxWin140` / `CLSID_WebBrowser` and loads its installer presentation via an external `iframe` pointing to `gfwsl.geforce.com`.
- **Bundled `NVIDIA App`, telemetry, and MS Store lock-in:** The stock flow drags in Chromium (`libcef.dll`), `NvContainer.*` services, `NvTelemetry`, and the `_nvtopps` plugin, while withholding the classic Win32 Control Panel behind Microsoft Store (leaving stripped or Windows LTSC installs without Control Panel access).

**OpenFrankenDriver v2** removes `NVI2` and `NVIDIA App` completely. Our unified native Rust installer [`src/setup_rust`](src/setup_rust) opens instantaneously (`< 50 ms`) and unpacks the embedded `OFB1` Brotli payload in the background, matches your exact GPU Hardware ID directly against the patched INF, imports the trust certificate natively via `crypt32.dll` (zero `certutil.exe`), installs via Windows SetupAPI & `pnputil` (immediately re-centering on display mode switches and overlapping VC++ runtimes), disables `_nvtopps` (`DisableLoad=1`), and deploys the standalone Win32 `nvcplui.exe` — finishing in **~1.5 minutes** total.

---

## Quick Install

1. **Download the installer** via the button above or directly from <!--OFD:DL_LINK_EN-->[Yandex Disk (~876 MiB / 918 MB)](https://disk.yandex.ru/d/lODLNMvupoOqmw)<!--/OFD:DL_LINK_EN-->.
2. *(If switching from broken builds or persistent Error 43)* Run **DDU (Display Driver Uninstaller)** in Windows Safe Mode first.
3. Launch `OpenFrankenDriver_v2.0.2_621.47.exe` *(if Windows SmartScreen prompts, click More info -> Run anyway — the package is signed with the project's local code-signing certificate; Windows `testsigning` mode is never required)*.
4. The setup window opens instantaneously (`< 50 ms`) while unpacking completes in the background:
   - Select components (Display Driver + Classic Win32 Control Panel, HD Audio, PhysX, VC++ Runtime, **NVIDIA Profile Inspector v3.0.2.1** — checked by default).
   - **When coming from official NVIDIA drivers**, **Clean Install** (`Чистая установка`) is checked automatically by default — after staging and validating the new INF, it stops stock `NVIDIA App`/`NvTelemetry` services, removes their directories, old OEM INFs, and shader caches while skipping the slow >2 GB export (`pnputil /export-driver` rollback backup is taken on non-clean replace/downgrade installs; if Windows needs a reboot to unload the previous kernel driver, setup offers a one-click reboot at the end).
   - **Block Windows Update driver overwrites** is enabled by default, snapshots pre-existing policies before blocking, and restores them automatically when unchecked or uninstalled.
   - An optional **Easy Anti-Cheat Compatibility Mode (WHQL Catalog)** checkbox is available (off by default). Most games do not need it — leaving it off keeps setup free of driver security warnings. Enable it only if an anti-cheat game (often with Secure Boot) fails with `Untrusted system file (nvldumdx.dll)` or "DX11/DX12 is not supported" — Windows will show 1 red dialog; click "Install this driver software anyway".
5. In **~1.5 minutes**, your mutant GPU initializes without Error 43, with the classic **NVIDIA Control Panel** added to your desktop context menu, Desktop, and Start Menu. The temporary unpack directory is removed automatically when setup exits (or on reboot via `MoveFileExW`).

> **CLI & Logs:**
> - Unattended install: `OpenFrankenDriver_v2.0.2_621.47.exe --silent` (`-s`, `/s`, `/q`, `--clean`, `--no-clean` / `--upgrade`, `--nvpi`, `--no-nvpi`, `--allow-wu-drivers` / `/allow-wu-drivers` / `--no-wu-block`, `--no-physx`, `--no-hdaudio`, `--no-nvcpl`, `--no-vcpp`, `--uninstall`, `--verify-installed`, `--lang=en|ru`, `--verify`, `--version`, `--help`, `--log-file <path>`, `--report-json <path>` are also supported; exits with `3010` when a kernel reboot is required).
> - Interactive anti-cheat compatibility mode: `--eac-compat` / `/eac-compat` (incompatible with `--silent`, `--uninstall`, `--verify`, `--validate-package`, and `--verify-installed`; displays 1 Windows Security confirmation dialog).
> - Diagnostics & automation (unified `.exe` or extracted `setup.exe`): `--verify` (`OFB1` CRC32 overlay check), `--dry-run` (full virtual simulation with zero OS mutations), `--validate-package` (including `--report-json`), `--verify-installed`, `--package-dir <path>`, `--log-file <path>`, `--report-json <path>`.
> - Uninstall: **Settings -> Installed apps -> OpenFrankenDriver**, or `"%ProgramFiles%\OpenFrankenDriver\uninstaller.exe" --uninstall` (`--silent` for silent uninstall).
> - Installer logs: `%ProgramData%\OpenFrankenDriver\setup.log` (fallback `%TEMP%\OpenFrankenDriver_setup.log`, or the **`Copy log`** button in setup UI). See [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) *(documentation in `docs/` is currently in Russian)*.

---

<a id="linux"></a>

## Linux Guide (Ubuntu 26.10+ & Other Distros)

> [!NOTE]
> **No custom driver download is needed on Linux.** Unlike Windows, mutant GPUs work directly with the **official proprietary NVIDIA driver** provided by your Linux distribution — you only need to enable `RM1457588=1` via a `modprobe` kernel module config.

### Step-by-Step Setup (Ubuntu 26.10 & General Linux)

1. **Install the official proprietary NVIDIA driver** via your distro's standard method (e.g. *Software & Updates -> Additional Drivers* or `ubuntu-drivers` on **Ubuntu 26.10**). **Do NOT reboot yet!**
2. **Before rebooting**, create `/etc/modprobe.d/99-frankendriver.conf` and regenerate initramfs (the command automatically picks `dracut` on **Ubuntu 26.10+** or `update-initramfs` on older Ubuntu / Debian releases):
   ```bash
   printf 'options nvidia_drm modeset=1\noptions nvidia_drm fbdev=1\noptions nvidia NVreg_PreserveVideoMemoryAllocations=1\noptions nvidia NVreg_RegistryDwords="RM1457588=1;"\n' | sudo tee /etc/modprobe.d/99-frankendriver.conf && if command -v dracut >/dev/null; then sudo dracut -f --regenerate-all; else sudo update-initramfs -u; fi
   ```
3. **Reboot your PC.**
4. **After rebooting**, verify that the GPU initializes and the kernel parameter is active:
   ```bash
   nvidia-smi
   grep RegistryDwords /proc/driver/nvidia/params
   ```
   The second command should output:
   ```text
   RegistryDwords: "RM1457588=1;"
   ```

<details>
<summary>What each line in <code>/etc/modprobe.d/99-frankendriver.conf</code> does</summary>

- `options nvidia NVreg_RegistryDwords="RM1457588=1;"` — applies the exact same mutant VBIOS bypass (`RM1457588=1`) used by the Windows driver.
- `options nvidia_drm modeset=1` & `fbdev=1` — enables DRM kernel mode setting and framebuffer support for Wayland, X11, and high-res TTYs.
- `options nvidia NVreg_PreserveVideoMemoryAllocations=1` — preserves video memory across suspend/resume cycles.
- Regenerating `initramfs` (`dracut` / `update-initramfs`) **before rebooting** ensures early-boot module loading picks up `/etc/modprobe.d/99-frankendriver.conf`.

</details>

---

## How to Build From Official NVIDIA Drivers

You can build OpenFrankenDriver v2 cleanly from any official NVIDIA DCH WHQL installer downloaded from [nvidia.com](https://www.nvidia.com/drivers).

### Method 1: Automated Build Script (Recommended)

1. Prerequisites: **Python 3.10+** (standard library only — `Pillow` is not required), **Rust (`cargo` / `rustc` MSVC)**, **7-Zip**, **Windows 10/11 SDK** (`rc.exe`, `makecat.exe`, `signtool.exe`), and **Visual Studio Build Tools** (MSVC linker).
2. Download an official clean NVIDIA WHQL installer from nvidia.com.
3. Run the single build command *(on first run without an existing certificate, launch an elevated Administrator prompt so `certutil` can register it in `Root` / `TrustedPublisher`)*:
   ```cmd
   python scripts/build.py --nvidia-exe "path\to\official_driver.exe"
   ```

   The builder automatically:
   - Extracts the official package and strips dangling cross-INF `CopyINF` entries (`nvpcf.inf`, `nvppc.inf`) across `Display.Driver\*.inf`;
   - Injects <!--OFD:MUTANT_GPUS_EN-->**70 mutant GPU entries**<!--/OFD:MUTANT_GPUS_EN--> from [`data/devices.json`](data/devices.json) with dynamic INF `SectionXXX` resolution (5- & 6-digit OS sections such as `17134` / `26200`) and Code 43 bypass (`RM1457588=1`);
   - Runs **NVI Phase Guard** across official `.nvi` manifests and builds a declarative `PhysX\physx_manifest.json`;
   - Extracts the standalone Win32 Control Panel (`nvcplui.exe`) from `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle`;
   - Prunes dead NVI2 remnants (`DisplayDriverExt.dll`, `DisplayDriverExt64.dll`), telemetry (`NvTelemetry64.dll`, `_nvtopps.dll`, `_DisplayDriverRAS.dll`, `nvprofileupdaterplugin.dll`, `_NvGSTPlugin.dll`), laptop OEM INFs (stripped by default; pass `--keep-oem-infs` to retain them), and **~610–640 MiB** of Linux/WSL2 GPU libraries (`*.so`, `nvidia-smi` ELF) inside `Display.Driver` cleanly from all INFs (pass `--keep-wsl` if you need WSL2 GPU compute);
   - Compiles and signs `nv_disp.cat` (`CatalogVersion=2`, `SHA256`) with an RFC3161 timestamp (or honest offline Authenticode when `--offline` is set);
   - Compiles and signs clean [`src/setup_rust`](src/setup_rust) (bundling signed `uninstaller.exe` in the package, with the embedded V12 unpacking animation screen, content-hash cache `build_cache/engine/<hash>/` + `--prebuilt-engine`), trims `NVI2` / `NvApp` / `NvTelemetry` / `ShadowPlay` / `FrameViewSDK`, bundles NVPI, runs pre-pack **Smoke Checks** (including WDK `infverif.exe` and dangling `AddReg`/`Services`/`RegisterDlls` validation across all package INFs), packs the `OFB1` (`Brotli q=7`) overlay onto unsigned `setup.exe`, and verifies signatures via `signtool verify /pa`.

---

### Method 2: Full Release Pipeline & Manual Steps

For a full release run (unit tests, Rust binary caching or `--rebuild-engine`, package validation, and optional docs/SVG sync via `--sync-docs`), use [`scripts/release.py`](scripts/release.py). Step-by-step manual CLI commands (`inject.py`, `makecat`, `signtool`, `cargo build`, and `ofb_pack.py` for `OFB1`) live in a single source of truth at [HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) and [ARCHITECTURE.md](docs/ARCHITECTURE.md).

---

## Security & Integrity

- **Zero patched kernel binaries:** `nvlddmkm.sys`, DirectX, Vulkan, CUDA, and OpenCL libraries remain byte-for-byte identical to NVIDIA's official WHQL build with their embedded Microsoft/NVIDIA signature intact. The project certificate signs the regenerated `nv_disp.cat` catalog, native `setup.exe`, and the monolithic `.exe`.
- **No `testsigning` mode:** `bcdedit /set testsigning on` is never enabled.
- **Anti-cheat compatibility:** **Easy Anti-Cheat**, **BattlEye**, **Riot Vanguard**, **VAC (CS2)**, and **FaceIT** work out of the box in most games because `nvlddmkm.sys` and user-mode libraries remain authentic. For games with strict catalog checks (often with Secure Boot enabled) that flag `nvldumdx.dll`, enable the optional `--eac-compat` WHQL-catalog mode (see [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md#4-игры-вылетают-или-падают-на-античите), documentation in Russian).

---

## Contributing & Hardware Submissions

- **If your mutant card is missing from [Supported Hardware](docs/SUPPORTED_DEVICES.md):** open an [Issue](https://github.com/lnp/OpenFrankenDriver/issues) with a **GPU-Z** screenshot and your exact **Hardware ID** — you can copy it in one click using the **`Copy log`** button in the installer header (`HWIDs: ...` line) or from Device Manager.
- **If you encounter an install error or driver issue:** open an [Issue](https://github.com/lnp/OpenFrankenDriver/issues) and paste the log copied via the **`Copy log`** button in the installer window *(or attach `%ProgramData%\OpenFrankenDriver\setup.log`)*. See [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) *(documentation in `docs/` is currently in Russian)*.

---

## License

The native installer (with built-in OFB1 unpacker), build scripts, and device database are licensed under the **MIT License** ([LICENSE](LICENSE)). NVIDIA driver binaries remain property of NVIDIA Corporation.
