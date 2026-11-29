<div align="center">

[![Русский](https://img.shields.io/badge/Язык-Русский-1f883d?style=for-the-badge)](README.md)
[![English](https://img.shields.io/badge/Language-English-0969da?style=for-the-badge)](#)

<br>

<a href="https://github.com/lnp/OpenFrankenDriver"><img src="assets/header.svg" alt="OpenFrankenDriver" width="100%"></a>
<br>

**Open-source native NVIDIA driver & pure-Rust installer for mobile-on-desktop mutant GPUs**  
*(RTX 4070m, RTX 4060m, RTX 3070m, RTX 3060m, RTX 2060m, GTX 1660m and 65+ other AD106/GA104/GA106/TU106 models)*

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![NVIDIA Driver Version](https://img.shields.io/badge/NVIDIA-621.40%20WHQL-76B900?logo=nvidia)](https://www.nvidia.com)
[![Anti-Cheat Ready](https://img.shields.io/badge/Anti--Cheat-EAC%20%7C%20BattlEye%20%7C%20Vanguard%20%7C%20VAC-success)](docs/ARCHITECTURE.md)
[![Platform](https://img.shields.io/badge/Windows-10%20%7C%2011%20(64--bit)-0078D6?logo=windows)](docs/SUPPORTED_DEVICES.md)

<br>

<a href="https://disk.yandex.ru/d/Pcw3GemKN-cOfQ"><img src="assets/btn_download_en.svg" alt="Download OpenFrankenDriver 621.40 v2 Beta (Yandex Disk, ~969 MB)" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://boosty.to/defrag"><img src="assets/btn_boosty.svg" alt="Support on Boosty" height="48"></a>

<br><br>

[**Engineering Blueprint**](#openfrankendriver-v2--engineering-blueprint) • [**Quick Install**](#quick-install) • [**Build From Source**](#how-to-build-from-official-nvidia-drivers) • [**Supported GPUs**](docs/SUPPORTED_DEVICES.md) • [**Architecture**](docs/ARCHITECTURE.md) • [**NVI2 Reversing**](docs/INSTALLER_REVERSE_ENGINEERING.md) • [**Troubleshooting**](docs/TROUBLESHOOTING.md)

</div>

---

## OpenFrankenDriver v2 — Engineering Blueprint

<table>
  <tbody>
    <tr>
      <td width="224" align="center" valign="middle">
        <img src="assets/kpi_v2_en.svg" width="212" alt="~77–86s, ~969 MB, 70+ GPU">
      </td>
      <td valign="middle">
        <img src="assets/tag_g1.svg" height="16" align="absmiddle" alt="01 /">&nbsp; Pure Rust Win32: zero NVI2, IE/MSHTML, or CEF<br>
        <img src="assets/tag_g2.svg" height="16" align="absmiddle" alt="02 /">&nbsp; Zero NvApp/telemetry (_nvtopps DisableLoad=1)<br>
        <img src="assets/tag_g3.svg" height="16" align="absmiddle" alt="03 /">&nbsp; Offline Win32 nvcplui.exe on Win 10/11 &amp; LTSC<br>
        <img src="assets/tag_g4.svg" height="16" align="absmiddle" alt="04 /">&nbsp; 70+ GPUs (RM1457588=1), PhysX, HDAudio, NVPI<br>
        <img src="assets/tag_g5.svg" height="16" align="absmiddle" alt="05 /">&nbsp; Untouched nvlddmkm.sys (EAC/VAC) + --uninstall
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

**OpenFrankenDriver v2** removes `NVI2` and `NVIDIA App` completely. Our multi-threaded Rust SFX launcher [`src/sfx_rust`](src/sfx_rust) (`sevenz-turbo`) extracts the package in **~5 seconds**, and [`src/setup_rust`](src/setup_rust) matches your exact GPU Hardware ID to the right INF (`nv_dispi.inf`), installs directly via Windows SetupAPI & `pnputil`, disables `_nvtopps` (`DisableLoad=1`), and deploys the standalone Win32 `nvcplui.exe` — finishing in **~77–86 seconds** total.

---

## Quick Install

1. **Download the installer** via the button above or directly from [Yandex Disk (~969 MB)](https://disk.yandex.ru/d/Pcw3GemKN-cOfQ).
2. *(If switching from broken builds or persistent Error 43)* Run **DDU (Display Driver Uninstaller)** in Windows Safe Mode first.
3. Launch `OpenFrankenDriver_v2_Beta_621.40.exe` *(if Windows SmartScreen prompts, click More info -> Run anyway — the package is signed with the project's local code-signing certificate; Windows `testsigning` mode is never required)*.
4. Unpacking finishes in **~5 seconds**, opening the setup window:
   - Select components (Display Driver + Win32 Control Panel, HD Audio, PhysX, VC++ Runtime, optional **NVIDIA Profile Inspector v3.0.2.1**).
   - **Recommended when coming from official NVIDIA drivers:** check **Clean Install** (`Чистая установка`) — it removes stock `NVIDIA App`/`NvTelemetry`, old OEM INFs, and shader caches after validating the new INF (if Windows needs a reboot to unload the previous kernel driver, setup asks once at the end; no second installer run is needed).
   - **Block Windows Update driver overwrites** is enabled by default so Windows Update does not silently replace your patched driver with stock WHQL (restoring Error 43 on mutants), while newer OpenFrankenDriver builds update normally.
5. In **~1.5 minutes**, your mutant GPU initializes without Error 43, with the classic **NVIDIA Control Panel** added to your desktop context menu, Desktop, and Start Menu.

> **CLI & Logs:**
> - Unattended install: `OpenFrankenDriver_v2_Beta_621.40.exe --silent` (`--clean`, `--nvpi`, and `--no-wu-block` are also supported; UI language auto-detects Windows locale or can be forced via `--lang=en` / `--lang=ru`).
> - Uninstall: **Settings -> Installed apps -> OpenFrankenDriver**, or `"C:\Program Files\OpenFrankenDriver\uninstaller.exe" --uninstall` (`--silent` for silent uninstall).
> - Installer logs: `C:\ProgramData\OpenFrankenDriver\setup.log` (fallback `%TEMP%\OpenFrankenDriver_setup.log`). See [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

---

## How to Build From Official NVIDIA Drivers

You can build OpenFrankenDriver v2 cleanly from any official NVIDIA DCH WHQL installer downloaded from [nvidia.com](https://www.nvidia.com/drivers).

### Method 1: Automated Build Script (Recommended)

1. Prerequisites: **Python 3.10+** (`pip install Pillow`), **Rust (`cargo` / `rustc` MSVC)**, **7-Zip**, **Windows 10/11 SDK** (`makecat.exe`, `signtool.exe`), and **Visual Studio Build Tools** (MSVC linker).
2. Download an official clean NVIDIA WHQL installer from nvidia.com.
3. Run the single build command:
   ```cmd
   python scripts/build.py --nvidia-exe "path\to\official_driver.exe"
   ```

   The builder automatically:
   - Extracts the official package and removes conflicting laptop `NVPCF` drivers;
   - Injects **70+ mutant GPU entries** from [`data/devices.json`](data/devices.json) with dynamic INF `SectionXXX` resolution (`17134` & `26200`) and Code 43 bypass (`RM1457588=1`);
   - Runs **NVI Phase Guard** across official `.nvi` manifests and builds a declarative `PhysX\physx_manifest.json`;
   - Extracts the standalone Win32 Control Panel (`nvcplui.exe`) from `Display.Driver\NVCPL\*.appx`;
   - Prunes hidden telemetry (`NvTelemetry64.dll`, `_nvtopps.dll`, `_DisplayDriverRAS.dll`, `nvprofileupdaterplugin.dll`) and **~610 MiB** of Linux/WSL2 GPU libraries (`*.so`, `nvidia-smi` ELF) inside `Display.Driver` cleanly from all INFs (pass `--keep-wsl` if you need WSL2 GPU compute, or `--desktop-only` to strip 42 laptop OEM INFs);
   - Compiles and signs `nv_disp.cat` (`CatalogVersion=2`, `SHA256`) with an RFC3161 DigiCert timestamp;
   - Compiles and signs [`src/setup_rust`](src/setup_rust), trims `NVI2` / `NvApp` / `NvTelemetry` / `ShadowPlay` / `FrameViewSDK`, bundles NVPI and the 17-game showcase, runs pre-pack **Smoke Checks**, builds the [`src/sfx_rust`](src/sfx_rust) stub, packs the monolithic `.exe`, and verifies signatures via `signtool verify /pa`.

---

### Method 2: Manual Step-by-Step Modification

1. **Extract Official Package**:
   Unpack the NVIDIA `.exe` with 7-Zip (`7z x "driver.exe" -obuild_work -y`).

2. **Patch `Display.Driver\nv_dispi.inf`**:
   Run `python scripts/inject.py build_work/Display.Driver/nv_dispi.inf` (strips `nvpcf.inf`, injects mutant hardware IDs for `[17134]` and `[26200]` from [`data/devices.json`](data/devices.json), and writes `HKR,,RM1457588,%REG_DWORD%,1` to active `nv_miscBase_addreg__*` sections).

3. **Certificate & Win32 Control Panel (`Display.NVCPL`)**:
   - Generate a signing cert (`powershell -ExecutionPolicy Bypass -File scripts/create_cert.ps1`) and copy `.cer` to `build_work/FrankenDriver/FrankenDriver.cer`;
   - Extract `nvcplui.exe`, `nvcpluir.dll`, `NvGpuUtilization.exe`, `nvImage.dll`, and `EULA.txt` from `build_work/Display.Driver/NVCPL/*.appx` into `build_work/Display.NVCPL/`, then delete `Display.Driver/NVCPL`.

4. **Generate & Sign Security Catalog (`nv_disp.cat`)**:
   Temporarily expand compressed `.dl_` / `.ex_` / `.sy_` payloads inside `Display.Driver` via `expand`, generate `nv_disp.cdf`, compile and sign with DigiCert RFC3161 timestamp, then remove temporary expanded copies:
   ```cmd
   makecat -v nv_disp.cdf
   signtool sign /f certs/OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 nv_disp.cat
   ```

5. **Compile Rust Binaries & Package Final `.exe`**:
   ```cmd
   set RUSTFLAGS=-C target-feature=+crt-static
   cargo build --release --manifest-path src/setup_rust/Cargo.toml
   cargo build --release --manifest-path src/sfx_rust/Cargo.toml
   ```
   Sign `setup.exe`, prepare `PhysX\physx_manifest.json`, `Showcase`, and `package_meta.json` (see [`scripts/beta_builder.py`](scripts/beta_builder.py)), pack `payload.7z` (`-m0=LZMA2:d24 -mf=off -mx=4 -ms=on`), prepend `sfx_stub.exe` + `;!@OFD@!1` metadata, and sign the final `.exe` (details in [HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) and [ARCHITECTURE.md](docs/ARCHITECTURE.md)).

---

## Security & Integrity

- **Zero patched kernel binaries:** `nvlddmkm.sys`, DirectX, Vulkan, CUDA, and OpenCL libraries remain byte-for-byte identical to NVIDIA's official WHQL build with their embedded Microsoft/NVIDIA signature intact. Only `nv_disp.cat` is regenerated and signed by the project certificate due to the added INF hardware IDs.
- **No `testsigning` mode:** `bcdedit /set testsigning on` is never enabled.
- **Anti-cheat compatibility:** **Easy Anti-Cheat**, **BattlEye**, **Riot Vanguard**, **VAC (CS2)**, and **FaceIT** operate normally because the loaded kernel module `nvlddmkm.sys` is authentic.

---

## Contributing & Hardware Submissions

If your mutant card is missing from [Supported Hardware](docs/SUPPORTED_DEVICES.md), open an [Issue](https://github.com/lnp/OpenFrankenDriver/issues) with its Hardware ID (from Device Manager) and a GPU-Z screenshot.

---

## License

The native installer, SFX launcher, build scripts, and device database are licensed under the **MIT License** ([LICENSE](LICENSE)). NVIDIA driver binaries remain property of NVIDIA Corporation.
