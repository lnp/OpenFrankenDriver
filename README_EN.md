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
      <td width="28%" valign="middle">
        <img src="assets/kpi_time_v2.svg" height="26" alt="~77–86s"><br>
        <sub>install (~4.7s sevenz-turbo)</sub><br><br>
        <h3>~969 MB</h3>
        <sub>monolithic Rust SFX</sub><br><br>
        <img src="assets/pill_v2.svg" alt="70+ GPU • 0 TELEMETRY">
      </td>
      <td valign="middle">
        <img src="assets/tag_g1.svg" height="18" align="absmiddle" alt="01/">&nbsp; Pure Rust &amp; Win32 GDI+: zero <code>NVI2</code>, 32-bit COM, <code>MSHTML</code>, Chromium, or network<br>
        <img src="assets/tag_g2.svg" height="18" align="absmiddle" alt="02/">&nbsp; <code>NvApp</code> and <code>NvTelemetry</code> removed; background <code>_nvtopps</code> disabled (<code>DisableLoad=1</code>)<br>
        <img src="assets/tag_g3.svg" height="18" align="absmiddle" alt="03/">&nbsp; Standalone Win32 <code>nvcplui.exe</code> Control Panel works offline on Win 10/11 &amp; LTSC<br>
        <img src="assets/tag_g4.svg" height="18" align="absmiddle" alt="04/">&nbsp; 70+ mutant GPUs (<code>RM1457588=1</code>), <code>PhysX</code>, <code>HD Audio</code>, <code>NVPI v3.0.2.1</code> &amp; 17 games<br>
        <img src="assets/tag_g5.svg" height="18" align="absmiddle" alt="05/">&nbsp; Untouched <code>nvlddmkm.sys</code> binary (testsigning Off, EAC/Vanguard) + <code>--uninstall</code>
      </td>
    </tr>
    <tr>
      <td width="28%" valign="middle">
        <img src="assets/kpi_time_nvi2_en.svg" height="26" alt="~4–5 min"><br>
        <sub>stock NVI2 runtime</sub><br><br>
        <h3>43 .inf</h3>
        <sub>&gt; 50 MB total before start</sub><br><br>
        <img src="assets/pill_nvi2.svg" alt="x86 COM • IE/MSHTML • CEF">
      </td>
      <td valign="middle">
        <img src="assets/tag_r1.svg" height="18" align="absmiddle" alt="01/">&nbsp; 32-bit x86 COM (<code>NVI2.DLL</code>, <code>NVI2UI.DLL</code>): <code>Installer2</code> cache &amp; 1.5–3 min startup stall<br>
        <img src="assets/tag_r2.svg" height="18" align="absmiddle" alt="02/">&nbsp; Embedded Internet Explorer (<code>MSHTML</code>): <code>AtlAxWin140</code> hosting <code>gfwsl.geforce.com</code> iframe<br>
        <img src="assets/tag_r3.svg" height="18" align="absmiddle" alt="03/">&nbsp; Bundled <code>NVIDIA App</code> &amp; telemetry: pulls Chromium (<code>libcef.dll</code>) and <code>NvTelemetry</code> bloat<br>
        <img src="assets/tag_r4.svg" height="18" align="absmiddle" alt="04/">&nbsp; Single-threaded scan of 43 laptop INFs (<code>nvlti.inf</code> 14.8 MB, etc.) via SetupDi
      </td>
    </tr>
  </tbody>
</table>

The **v2** architecture is powered by two open-source **Rust + Win32 GDI/GDI+** binaries: the parallel `sevenz-turbo` SFX launcher [`src/sfx_rust`](src/sfx_rust) and the native Windows SetupAPI installer/uninstaller [`src/setup_rust`](src/setup_rust).

---

## Quick Install

1. **Download the installer** via the button above or directly from [Yandex Disk (~969 MB)](https://disk.yandex.ru/d/Pcw3GemKN-cOfQ).
2. *(Recommended if switching from older/broken drivers)* Run **DDU (Display Driver Uninstaller)** in Windows Safe Mode first.
3. Launch `OpenFrankenDriver_v2_Beta_621.40.exe` *(if Windows SmartScreen prompts, click More info -> Run anyway — the package is signed with the project's local code-signing certificate)*.
4. Unpacking finishes in **~5 seconds**, opening the setup window: select components (Driver + Win32 Control Panel, HD Audio, PhysX, VC++ Runtime, optional **Clean Install** and **NVIDIA Profile Inspector v3.0.2.1**) and click **Install**.
5. In **~1.5 minutes**, your mutant GPU initializes without Error 43 or red security popups, with the classic **NVIDIA Control Panel** added to your desktop context menu and Start Menu.

> Unattended CLI flags are supported: `--silent`, `--clean`, `--nvpi`, `--uninstall`. See [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md) for diagnostics and removal details.

---

## How to Build From Official NVIDIA Drivers

You can build OpenFrankenDriver cleanly from any official NVIDIA DCH WHQL installer downloaded from nvidia.com.

### Method 1: Automated Build Script (Recommended)

1. Prerequisites: **Python 3.10+** (`pip install pefile Pillow`), **7-Zip**, **Windows 10/11 SDK** (`makecat.exe`, `signtool.exe`), and **Rust (`cargo` / `rustc` MSVC)** when building the v2 native installer (`--beta-installer`).
2. Download an official clean NVIDIA WHQL installer from nvidia.com.
3. Run **v2 Beta build (pure-Rust installer, zero `NVI2`)**:
   ```cmd
   python scripts/build.py --nvidia-exe "path\to\official_driver.exe" --beta-installer
   ```
   *(Omit `--beta-installer` for legacy 1.x `NVI2` packaging; add `--slim` to strip `NVIDIA App`/telemetry in 1.x mode.)*

   The builder automatically:
   - Extracts the official package and removes conflicting laptop `NVPCF` drivers;
   - Injects **70+ mutant GPU entries** from [`data/devices.json`](data/devices.json) with dynamic INF `SectionXXX` resolution (`17134` & `26200`) and Code 43 bypass (`RM1457588=1`);
   - Compiles and signs `nv_disp.cat` with an RFC3161 DigiCert timestamp (expanding compressed DLSS payloads prior to hashing);
   - Extracts the standalone Win32 Control Panel (`nvcplui.exe`) from `NVCPL\*.appx`;
   - Runs **Smoke Checks** and `.nvi` **Phase Guard**, compiles [`src/setup_rust`](src/setup_rust) and [`src/sfx_rust`](src/sfx_rust), packs the monolithic `.exe`, and verifies signatures via `signtool verify /pa`.

---

### Method 2: Manual Step-by-Step Modification (v2 & 1.x Pipeline)

1. **Extract Official Package**:
   Unpack the NVIDIA `.exe` with 7-Zip, delete `NVPCF`, and expand compressed DLSS binaries if present (`expand Display.Driver\ngx-builtins\nvngx_dlssd.dl_ Display.Driver\ngx-builtins\nvngx_dlssd.dll`).

2. **Patch `Display.Driver\nv_dispi.inf`**:
   - Locate `[NVIDIA_Devices.NTamd64.10.0...17134]` and `[NVIDIA_Devices.NTamd64.10.0...26200]` and append device rows from [`data/devices.json`](data/devices.json);
   - Append the Code 43 fix inside `nv_miscBase_addreg__*` sections:
     ```ini
     HKR,,RM1457588,%REG_DWORD%,1
     ```

3. **Generate & Sign Security Catalog (`nv_disp.cat`)**:
   - Build `nv_disp.cdf` covering `Display.Driver`;
   - Compile and sign with DigiCert RFC3161 timestamp:
     ```cmd
     makecat -v nv_disp.cdf
     signtool sign /f certs/OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 nv_disp.cat
     ```

4. **Extract Win32 Control Panel (`Display.NVCPL`)**:
   Extract `nvcplui.exe`, `nvcpluir.dll`, `NvGpuUtilization.exe`, `nvImage.dll`, and `EULA.txt` from `Display.Driver\NVCPL\*.appx` into `Display.NVCPL` (in v2, `setup.exe` handles deployment, shortcuts, and `EnableNvcplUIOnDCH` directly; 1.x uses `NVCPL.nvi` + `install_helper.exe`).

5. **Compile Rust Binaries & Package Final `.exe` (v2 Beta)**:
   - Build `setup.exe` and `sfx_stub.exe`:
     ```cmd
     cargo build --release --manifest-path src/setup_rust/Cargo.toml
     cargo build --release --manifest-path src/sfx_rust/Cargo.toml
     ```
   - Assemble the staged payload (`Display.Driver`, `Display.NVCPL`, `HDAudio`, `PhysX` with `physx_manifest.json`, `Showcase`, `OpenFrankenDriver.cer`, `setup.exe`), pack `payload.7z` (`-m0=LZMA2:d24 -mf=off -mx=4 -ms=on`), and attach + sign via `scripts/beta_builder.py` (see [HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) and [ARCHITECTURE.md](docs/ARCHITECTURE.md)).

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
