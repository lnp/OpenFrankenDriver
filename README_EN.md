<div align="center">

[![Русский](https://img.shields.io/badge/Язык-Русский-1f883d?style=for-the-badge)](README.md)
[![English](https://img.shields.io/badge/Language-English-0969da?style=for-the-badge)](#)

<br>

<a href="https://github.com/lnp/OpenFrankenDriver"><img src="assets/header.svg" alt="OpenFrankenDriver" width="100%"></a>
<br>

**Open-source native NVIDIA driver & pure-Rust installer for mobile-on-desktop mutant GPUs**  
*(RTX 4070m, RTX 4060m, RTX 3070m, RTX 3060m, RTX 2060m, GTX 1660m and 64 other AD106/GA104/GA106/TU106 configurations)*

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![NVIDIA Driver Version](https://img.shields.io/badge/NVIDIA-621.40%20WHQL-76B900?logo=nvidia)](https://www.nvidia.com)
[![Anti-Cheat Ready](https://img.shields.io/badge/Anti--Cheat-EAC%20%7C%20BattlEye%20%7C%20Vanguard%20%7C%20VAC-success)](docs/ARCHITECTURE.md)
[![Platform](https://img.shields.io/badge/Windows-10%20%7C%2011%20(64--bit)-0078D6?logo=windows)](docs/SUPPORTED_DEVICES.md)

<br>

<a href="https://disk.yandex.ru/d/hukdz2y3uE8GzQ"><img src="assets/btn_download_en.svg" alt="Download OpenFrankenDriver 621.40 v2 Beta (Yandex Disk, ~809 MiB)" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://boosty.to/defrag"><img src="assets/btn_boosty.svg" alt="Support on Boosty" height="48"></a>
<br>
<a href="https://disk.yandex.ru/d/Tr1OtMxW69En1Q"><img src="assets/btn_download_v1_en.svg" alt="Download OpenFrankenDriver 621.47 WHQL (v1.1.1) — Yandex Disk" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://github.com/lnp/openfrankendriver_v1"><img src="assets/btn_github_v1.svg" alt="OpenFrankenDriver v1 (621.47 WHQL, NVI2) on GitHub" height="48"></a>

<br><br>

[**Engineering Blueprint**](#openfrankendriver-v2--engineering-blueprint) • [**Quick Install**](#quick-install) • [**Releases & Changelog**](https://github.com/lnp/OpenFrankenDriver/releases) • [**Build From Source**](#how-to-build-from-official-nvidia-drivers) • [**Supported GPUs**](docs/SUPPORTED_DEVICES.md) • [**Architecture**](docs/ARCHITECTURE.md) • [**NVI2 Reversing**](docs/INSTALLER_REVERSE_ENGINEERING.md) • [**Troubleshooting**](docs/TROUBLESHOOTING.md)

</div>

---

## OpenFrankenDriver v2 — Engineering Blueprint

<table>
  <tbody>
    <tr>
      <td width="224" align="center" valign="middle">
        <img src="assets/kpi_v2_en.svg" width="212" alt="~77–86s, ~809 MiB, 70 GPU">
      </td>
      <td valign="middle">
        <img src="assets/tag_g1.svg" height="16" align="absmiddle" alt="01 /">&nbsp; Pure Rust Win32: zero NVI2, IE/MSHTML, or CEF<br>
        <img src="assets/tag_g2.svg" height="16" align="absmiddle" alt="02 /">&nbsp; Zero NvApp/telemetry (_nvtopps DisableLoad=1)<br>
        <img src="assets/tag_g3.svg" height="16" align="absmiddle" alt="03 /">&nbsp; Offline Win32 nvcplui.exe on Win 10/11 &amp; LTSC<br>
        <img src="assets/tag_g4.svg" height="16" align="absmiddle" alt="04 /">&nbsp; 70 GPUs (RM1457588=1), PhysX, HDAudio, NVPI, 17 games<br>
        <img src="assets/tag_g5.svg" height="16" align="absmiddle" alt="05 /">&nbsp; Untouched nvlddmkm.sys (EAC/Vanguard) + --uninstall
      </td>
    </tr>
    <tr>
      <td width="224" align="center" valign="middle">
        <img src="assets/kpi_nvi2_en.svg" width="212" alt="~4–5 min, 43 .inf, x86 COM">
      </td>
      <td valign="middle">
        <img src="assets/tag_r1.svg" height="16" align="absmiddle" alt="01 /">&nbsp; 32-bit x86 COM (NVI2): Installer2 startup stall<br>
        <img src="assets/tag_r2.svg" height="16" align="absmiddle" alt="02 /">&nbsp; Embedded IE (MSHTML): AtlAxWin140 + gfwsl iframe<br>
        <img src="assets/tag_r3.svg" height="16" align="absmiddle" alt="03 /">&nbsp; Bundles NVIDIA App (libcef.dll) &amp; NvTelemetry<br>
        <img src="assets/tag_r4.svg" height="16" align="absmiddle" alt="04 /">&nbsp; Single-thread scan of 43 INFs (&gt;50 MB) pre-setup
      </td>
    </tr>
  </tbody>
</table>

### Why We Replaced NVIDIA's Official Installer (`NVI2`)

NVIDIA's stock installer carries a 2000s-era COM legacy stack bundled with modern telemetry bloat. Every installation suffers from:

- **1.5–3 minutes wasted before setup even starts:** Its 32-bit x86 COM engine (`NVI2.DLL`, `NVI2UI.DLL`) parses all **43 `.inf` files** single-threaded (>50 MB total, including the 14.8 MB laptop `nvlti.inf`), evaluates the `.nvi` dependency graph, and populates `Installer2` cache before invoking PnP. Total install time reaches **~4–5 minutes**.
- **Embedded Internet Explorer (`MSHTML`) UI:** `NVI2UI.DLL` hosts `AtlAxWin140` / `CLSID_WebBrowser` and loads its installer presentation via an external `iframe` pointing to `gfwsl.geforce.com`.
- **Bundled `NVIDIA App`, telemetry, and MS Store lock-in:** The stock flow drags in Chromium (`libcef.dll`), `NvContainer.*` services, `NvTelemetry`, and the `_nvtopps` plugin, while withholding the classic Win32 Control Panel behind Microsoft Store (leaving stripped or Windows LTSC installs without Control Panel access).

**OpenFrankenDriver v2** removes `NVI2` and `NVIDIA App` completely. Our multi-threaded Rust SFX launcher [`src/sfx_rust`](src/sfx_rust) (`sevenz-turbo`) extracts the package in **~5–9 seconds**, and [`src/setup_rust`](src/setup_rust) matches your exact GPU Hardware ID (preferring exact `&SUBSYS_` OEM INFs over generic `nv_dispi.inf`), installs directly via Windows SetupAPI & `pnputil`, disables `_nvtopps` (`DisableLoad=1`), and deploys the standalone Win32 `nvcplui.exe` — finishing in **~77–86 seconds** total.

---

## Quick Install

1. **Download the installer** via the button above or directly from [Yandex Disk (~809 MiB / 849 MB)](https://disk.yandex.ru/d/hukdz2y3uE8GzQ).
2. *(If switching from broken builds or persistent Error 43)* Run **DDU (Display Driver Uninstaller)** in Windows Safe Mode first.
3. Launch `OpenFrankenDriver_v2_Beta_621.40.exe` *(if Windows SmartScreen prompts, click More info -> Run anyway — the package is signed with the project's local code-signing certificate; Windows `testsigning` mode is never required)*.
4. Unpacking finishes in **~5–9 seconds**, opening the setup window:
   - Select components (Display Driver + Classic Win32 Control Panel, HD Audio, PhysX, VC++ Runtime, **NVIDIA Profile Inspector v3.0.2.1** — checked by default).
   - **Recommended when coming from official NVIDIA drivers:** check **Clean Install** (`Чистая установка`) — after validating the new INF and exporting the previous Display OEM (`pnputil /export-driver`) for rollback, it stops stock `NVIDIA App`/`NvTelemetry` services, removes their directories, old OEM INFs, and shader caches (if Windows needs a reboot to unload the previous kernel driver, setup asks once at the end).
   - **Block Windows Update driver overwrites** is enabled by default, snapshots pre-existing policies before blocking, and restores them automatically when unchecked or uninstalled.
5. In **~1.5 minutes**, your mutant GPU initializes without Error 43, with the classic **NVIDIA Control Panel** added to your desktop context menu, Desktop, and Start Menu. Temporary SFX unpack files are removed automatically when setup exits (or on reboot via `MoveFileExW`).

> **CLI & Logs:**
> - Unattended install: `OpenFrankenDriver_v2_Beta_621.40.exe --silent` (`/s`, `/q`, `--clean`, `--nvpi`, `--no-nvpi`, `--no-wu-block`, `--no-physx`, `--no-hdaudio`, `--no-nvcpl`, `--no-vcpp`, `--lang=en|ru`, `--verify`, `--version`, `--help` are also supported; exits with `3010` when a reboot is required).
> - Diagnostics & automation (`setup.exe`): `--dry-run` (full virtual simulation with zero OS mutations), `--validate-package`, `--verify-installed`, `--package-dir <path>`, `--log-file <path>`, `--report-json <path>`.
> - Uninstall: **Settings -> Installed apps -> OpenFrankenDriver**, or `"%ProgramFiles%\OpenFrankenDriver\uninstaller.exe" --uninstall` (`--silent` for silent uninstall).
> - Installer logs: `%ProgramData%\OpenFrankenDriver\setup.log` (fallback `%TEMP%\OpenFrankenDriver_setup.log`, or the **`Copy log`** button in setup UI). See [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) *(documentation in `docs/` is currently in Russian)*.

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
   - Injects **70 mutant GPU entries** from [`data/devices.json`](data/devices.json) with dynamic INF `SectionXXX` resolution (5- & 6-digit OS sections such as `17134` / `26200`) and Code 43 bypass (`RM1457588=1`);
   - Runs **NVI Phase Guard** across official `.nvi` manifests and builds a declarative `PhysX\physx_manifest.json`;
   - Extracts the standalone Win32 Control Panel (`nvcplui.exe`) from `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle`;
   - Prunes dead NVI2 remnants (`DisplayDriverExt.dll`, `DisplayDriverExt64.dll`), telemetry (`NvTelemetry64.dll`, `_nvtopps.dll`, `_DisplayDriverRAS.dll`, `nvprofileupdaterplugin.dll`), laptop OEM INFs (stripped by default; pass `--keep-oem-infs` to retain them), and **~610 MiB** of Linux/WSL2 GPU libraries (`*.so`, `nvidia-smi` ELF) inside `Display.Driver` cleanly from all INFs (pass `--keep-wsl` if you need WSL2 GPU compute);
   - Compiles and signs `nv_disp.cat` (`CatalogVersion=2`, `SHA256`) with an RFC3161 timestamp (or honest offline Authenticode when `--offline` is set);
   - Compiles and signs [`src/setup_rust`](src/setup_rust) with the baked V12+ ASCII/Braille 17-game showcase (`data/showcase_v12.bin`, fast DIBSection renderer, content-hash cache `build_cache/engine/<hash>/` + `--prebuilt-engine`), trims `NVI2` / `NvApp` / `NvTelemetry` / `ShadowPlay` / `FrameViewSDK`, bundles NVPI, runs pre-pack **Smoke Checks** (including WDK `infverif.exe` and dangling `AddReg`/`Services`/`RegisterDlls` validation across all package INFs), builds the [`src/sfx_rust`](src/sfx_rust) stub, packs the monolithic `.exe`, and verifies signatures via `signtool verify /pa`.

---

### Method 2: Manual Step-by-Step Modification

> For complete, repeatable builds [`scripts/build.py`](scripts/build.py) is recommended, as manual assembly requires constructing `nv_disp.cdf`, `physx_manifest.json`, `Showcase`, and signing every artifact. Key stage commands below (see [HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) for details):

1. **Extract Official Package**:
   ```cmd
   7z x "driver.exe" -obuild_work -y
   ```
2. **Patch `Display.Driver\nv_dispi.inf`**:
   ```cmd
   python scripts/inject.py build_work/Display.Driver/nv_dispi.inf
   ```
3. **Certificate & Win32 Control Panel (`Display.NVCPL`)**:
   - Generate a signing cert (`powershell -ExecutionPolicy Bypass -File scripts/create_cert.ps1`) and copy `.cer` to `build_work/FrankenDriver/FrankenDriver.cer`;
   - Extract `nvcplui.exe`, `nvcpluir.dll`, `NvGpuUtilization.exe`, `nvImage.dll`, and `EULA.txt` from `build_work/Display.Driver/NVCPL/*.appx` into `build_work/Display.NVCPL/`, then delete `Display.Driver/NVCPL`.
4. **Generate & Sign Security Catalog (`build_work\Display.Driver\nv_disp.cat`)**:
   Temporarily expand `.dl_` / `.ex_` / `.sy_` payloads inside `build_work\Display.Driver` via `expand`, write `nv_disp.cdf` (`[CatalogHeader]` `CatalogVersion=2` + `<HASH>tag=relpath` for every file in `Display.Driver`), compile and sign, then delete `nv_disp.cdf` and expanded copies:
   ```cmd
   pushd build_work\Display.Driver
   makecat -v nv_disp.cdf
   signtool sign /f ..\..\certs\OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 nv_disp.cat
   popd
   ```
5. **Compile Rust Binaries & Package Final `.exe`**:
   ```cmd
   set RUSTFLAGS=-C target-feature=+crt-static
   cargo build --release --manifest-path src/Cargo.toml -p open_franken_setup -p open_franken_sfx
   ```
   Sign `setup.exe`, prepare `PhysX\physx_manifest.json`, `NVProfileInspector`, `Showcase`, and `package_meta.json` (see [`scripts/beta_builder.py`](scripts/beta_builder.py)), pack `payload.7z` (`-m0=LZMA2:d24 -mf=off -mx=4 -ms=on -mmt=16`), prepend `sfx_stub.exe` + `;!@OFD@!1` ... `version=<ver>` ... `install_dir=...` ... `;!@OFD_END@!`, append `payload.7z`, and sign the final `.exe`.

---

## Security & Integrity

- **Zero patched kernel binaries:** `nvlddmkm.sys`, DirectX, Vulkan, CUDA, and OpenCL libraries remain byte-for-byte identical to NVIDIA's official WHQL build with their embedded Microsoft/NVIDIA signature intact. The project certificate signs the regenerated `nv_disp.cat` catalog, native `setup.exe`, and the monolithic `.exe`.
- **No `testsigning` mode:** `bcdedit /set testsigning on` is never enabled.
- **Anti-cheat compatibility:** **Easy Anti-Cheat**, **BattlEye**, **Riot Vanguard**, **VAC (CS2)**, and **FaceIT** operate normally because the loaded kernel module `nvlddmkm.sys` is authentic.

---

## Contributing & Hardware Submissions

If your mutant card is missing from [Supported Hardware](docs/SUPPORTED_DEVICES.md), open an [Issue](https://github.com/lnp/OpenFrankenDriver/issues) with its Hardware ID (from Device Manager) and a GPU-Z screenshot.

---

## License

The native installer, SFX launcher, build scripts, and device database are licensed under the **MIT License** ([LICENSE](LICENSE)). NVIDIA driver binaries remain property of NVIDIA Corporation.
