<div align="center">

[![Русский](https://img.shields.io/badge/Язык-Русский-1f883d?style=for-the-badge)](#)
[![English](https://img.shields.io/badge/Language-English-0969da?style=for-the-badge)](README_EN.md)

<br>

<a href="https://github.com/lnp/OpenFrankenDriver"><img src="assets/header.svg" alt="OpenFrankenDriver" width="100%"></a>
<br>

**Открытый нативный драйвер NVIDIA с установщиком на Rust для мобильно-десктопных видеокарт-мутантов**  
*(RTX 4070m, RTX 4060m, RTX 3070m, RTX 3060m, RTX 2060m, GTX 1660m и ещё 65+ моделей на чипах AD106/GA104/GA106/TU106)*

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![NVIDIA Driver Version](https://img.shields.io/badge/NVIDIA-621.40%20WHQL-76B900?logo=nvidia)](https://www.nvidia.com)
[![Anti-Cheat Ready](https://img.shields.io/badge/Anti--Cheat-EAC%20%7C%20BattlEye%20%7C%20Vanguard%20%7C%20VAC-success)](docs/ARCHITECTURE.md)
[![Platform](https://img.shields.io/badge/Windows-10%20%7C%2011%20(64--bit)-0078D6?logo=windows)](docs/SUPPORTED_DEVICES.md)

<br>

<a href="https://disk.yandex.ru/d/Pcw3GemKN-cOfQ"><img src="assets/btn_download_ru.svg" alt="Скачать OpenFrankenDriver 621.40 v2 Beta (Яндекс Диск, ~969 МБ)" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://boosty.to/defrag"><img src="assets/btn_boosty.svg" alt="Поддержать проект на Boosty" height="48"></a>

<br><br>

[**Ключевые возможности**](#openfrankendriver-v2--инженерная-сводка) • [**Быстрая установка**](#быстрая-установка) • [**Сборка с нуля**](#как-собрать-драйвер-самостоятельно) • [**Видеокарты**](docs/SUPPORTED_DEVICES.md) • [**Архитектура**](docs/ARCHITECTURE.md) • [**Разбор NVI2**](docs/INSTALLER_REVERSE_ENGINEERING.md) • [**Проблемы**](docs/TROUBLESHOOTING.md)

</div>

---

## OpenFrankenDriver v2 — инженерная сводка

<table>
  <tbody>
    <tr>
      <td width="28%" valign="middle">
        <img src="assets/kpi_time_v2.svg" height="26" alt="~77–86s"><br>
        <sub>установка (~4.7с распаковка)</sub><br><br>
        <h3>~969 MB</h3>
        <sub>монолитный Rust SFX</sub><br><br>
        <img src="assets/pill_v2.svg" alt="70+ GPU • 0 TELEMETRY">
      </td>
      <td valign="middle">
        <img src="assets/tag_g1.svg" height="18" align="absmiddle" alt="01/">&nbsp; Чистый Rust и Win32 GDI+: без <code>NVI2</code>, 32-bit COM, <code>MSHTML</code>, Chromium и сети<br>
        <img src="assets/tag_g2.svg" height="18" align="absmiddle" alt="02/">&nbsp; Вырезаны <code>NvApp</code> и <code>NvTelemetry</code>; фоновый <code>_nvtopps</code> отключён (<code>DisableLoad=1</code>)<br>
        <img src="assets/tag_g3.svg" height="18" align="absmiddle" alt="03/">&nbsp; Автономная панель <code>nvcplui.exe</code> для любых Windows 10/11 и LTSC без Store<br>
        <img src="assets/tag_g4.svg" height="18" align="absmiddle" alt="04/">&nbsp; 70+ карт-мутантов (<code>RM1457588=1</code>), <code>PhysX</code>, <code>HD Audio</code>, <code>NVPI v3.0.2.1</code> и 17 игр<br>
        <img src="assets/tag_g5.svg" height="18" align="absmiddle" alt="05/">&nbsp; Нетронутый <code>nvlddmkm.sys</code> без патча ядра (EAC/Vanguard OK) + CLI <code>--uninstall</code>
      </td>
    </tr>
    <tr>
      <td width="28%" valign="middle">
        <img src="assets/kpi_time_nvi2_ru.svg" height="26" alt="~4–5 мин"><br>
        <sub>время штатного NVI2</sub><br><br>
        <h3>43 .inf</h3>
        <sub>в сумме &gt; 50 МБ до старта</sub><br><br>
        <img src="assets/pill_nvi2.svg" alt="x86 COM • IE/MSHTML • CEF">
      </td>
      <td valign="middle">
        <img src="assets/tag_r1.svg" height="18" align="absmiddle" alt="01/">&nbsp; 32-битный x86 COM (<code>NVI2.DLL</code>, <code>NVI2UI.DLL</code>): кэш <code>Installer2</code> и 1.5–3 мин фриз старта<br>
        <img src="assets/tag_r2.svg" height="18" align="absmiddle" alt="02/">&nbsp; Встроенный Internet Explorer (<code>MSHTML</code>): <code>AtlAxWin140</code> и <code>iframe</code> с <code>gfwsl.geforce.com</code><br>
        <img src="assets/tag_r3.svg" height="18" align="absmiddle" alt="03/">&nbsp; Навязанный <code>NVIDIA App</code> и службы: тянет Chromium (<code>libcef.dll</code>) и <code>NvTelemetry</code><br>
        <img src="assets/tag_r4.svg" height="18" align="absmiddle" alt="04/">&nbsp; Однопоточный парсинг 43 ноутбучных INF (<code>nvlti.inf</code> 14.8 МБ и др.) до этапа setup
      </td>
    </tr>
  </tbody>
</table>

В основе ветки **v2** лежат два собственных открытых бинарника на **Rust + Win32 GDI/GDI+**: многопоточный SFX-распаковщик [`src/sfx_rust`](src/sfx_rust) (`sevenz-turbo`) и установщик/деинсталлятор [`src/setup_rust`](src/setup_rust), работающий напрямую через Windows SetupAPI.

---

## Быстрая установка

1. **Скачайте установщик** по кнопке в шапке или прямой ссылке: [Яндекс Диск (~969 МБ)](https://disk.yandex.ru/d/Pcw3GemKN-cOfQ).
2. *(Рекомендуется при переходе со старых/битых сборок)* Удалите предыдущий драйвер через **DDU (Display Driver Uninstaller)** в безопасном режиме.
3. Запустите `OpenFrankenDriver_v2_Beta_621.40.exe` *(при срабатывании Windows SmartScreen нажмите «Подробнее» -> «Выполнить в любом случае» — пакет подписан локальным сертификатом проекта)*.
4. Распаковка займёт **~5 секунд**, после чего откроется окно установщика: выберите нужные компоненты (драйвер + Win32 Панель управления, HD Audio, PhysX, VC++ Runtime, опционально **Чистую установку** и **NVIDIA Profile Inspector v3.0.2.1**) и нажмите **«Установить»**.
5. Через **~1.5 минуты** драйвер встанет без Ошибки 43 и предупреждений безопасности, а классическая **Панель управления NVIDIA** появится в контекстном меню рабочего стола и в меню «Пуск».

> Поддерживаются тихие ключи CLI: `--silent`, `--clean`, `--nvpi`, `--uninstall`. Подробная диагностика и удаление описаны в [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

---

## Как собрать драйвер самостоятельно

Вы можете взять любой официальный чистый установщик NVIDIA DCH WHQL с nvidia.com и собрать собственный пакет OpenFrankenDriver из открытых исходников.

### Способ 1: Автоматическая сборка скриптом (Рекомендуется)

1. Установите зависимости: **Python 3.10+** (`pip install pefile Pillow`), **7-Zip**, **Windows 10/11 SDK** (`makecat.exe`, `signtool.exe`), а для сборки нативного установщика v2 (`--beta-installer`) — **Rust (`cargo` / `rustc` MSVC)**.
2. Скачайте чистый драйвер NVIDIA WHQL с сайта NVIDIA.
3. Запустите сборку **v2 Beta (нативный Rust-установщик без `NVI2`)**:
   ```cmd
   python scripts/build.py --nvidia-exe "путь\к\официальному_драйверу.exe" --beta-installer
   ```
   *(Для классической сборки 1.x с `NVI2` запустите без `--beta-installer`, с флагом `--slim` для вырезания `NVIDIA App`/телеметрии.)*

   Скрипт автоматически:
   - Распакует официальный драйвер и удалит конфликтующий `NVPCF`;
   - Внедрит **70+ конфигураций видеокарт-мутантов** из [`data/devices.json`](data/devices.json) с динамическим определением INF-секций (`17134` / `26200`) и фиксом Ошибки 43 (`RM1457588=1`);
   - Пересоберёт и подпишет каталог безопасности `nv_disp.cat` со штампом времени RFC3161 DigiCert (включая расшифровку сжатых DLSS-библиотек перед хешированием);
   - Извлечёт автономную Win32 Панель управления (`nvcplui.exe`) из `NVCPL\*.appx`;
   - Выполнит **Smoke Check** и **Phase Guard** `.nvi`-фаз, скомпилирует [`src/setup_rust`](src/setup_rust) и [`src/sfx_rust`](src/sfx_rust), запакует монолитный `.exe` и проверит подпись через `signtool verify /pa`.

---

### Способ 2: Ручная сборка шаг за шагом (пайплайн v2 и 1.x)

1. **Распаковка исходного пакета NVIDIA**:
   Распакуйте официальный `.exe` от NVIDIA через 7-Zip в рабочую папку, удалите `NVPCF` (ноутбучный контроллер питания) и расшифруйте сжатые DLSS-библиотеки при наличии (`expand Display.Driver\ngx-builtins\nvngx_dlssd.dl_ Display.Driver\ngx-builtins\nvngx_dlssd.dll`).

2. **Модификация `Display.Driver\nv_dispi.inf`**:
   - Найдите секции `[NVIDIA_Devices.NTamd64.10.0...17134]` и `[NVIDIA_Devices.NTamd64.10.0...26200]` и добавьте строки Hardware ID из [`data/devices.json`](data/devices.json);
   - В секции `nv_miscBase_addreg__*` добавьте параметр снятия Ошибки 43:
     ```ini
     HKR,,RM1457588,%REG_DWORD%,1
     ```

3. **Генерация и подпись каталога безопасности (`nv_disp.cat`)**:
   - Сформируйте список файлов `nv_disp.cdf` для папки `Display.Driver`;
   - Соберите каталог и подпишите его с меткой времени DigiCert:
     ```cmd
     makecat -v nv_disp.cdf
     signtool sign /f certs/OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 nv_disp.cat
     ```

4. **Извлечение Win32 Панели управления (`Display.NVCPL`)**:
   Извлеките `nvcplui.exe`, `nvcpluir.dll`, `NvGpuUtilization.exe`, `nvImage.dll`, `EULA.txt` из `Display.Driver\NVCPL\*.appx` в каталог `Display.NVCPL` (в ветке v2 деплой, ярлыки и ветки реестра `EnableNvcplUIOnDCH` выполняет сам `setup.exe`, в ветке 1.x используется `NVCPL.nvi` + `install_helper.exe`).

5. **Сборка нативных Rust-бинарников и финального `.exe` (v2 Beta)**:
   - Соберите `setup.exe` и `sfx_stub.exe`:
     ```cmd
     cargo build --release --manifest-path src/setup_rust/Cargo.toml
     cargo build --release --manifest-path src/sfx_rust/Cargo.toml
     ```
   - Подготовьте стейджинг-папку (`Display.Driver`, `Display.NVCPL`, `HDAudio`, `PhysX` с `physx_manifest.json`, `Showcase`, сертификат `OpenFrankenDriver.cer`, `setup.exe`), запакуйте в `payload.7z` (`-m0=LZMA2:d24 -mf=off -mx=4 -ms=on`) и соберите монолитный подписанный `.exe` через `scripts/beta_builder.py` (подробнее — в [HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) и [ARCHITECTURE.md](docs/ARCHITECTURE.md)).

---

## Целостность и безопасность

- **Нет патченных бинарников ядра:** `nvlddmkm.sys` и системные библиотеки NVIDIA (DirectX, Vulkan, CUDA, OpenCL) не изменяются и сохраняют заводскую встроенную подпись Microsoft/NVIDIA WHQL. Подписью проекта заверяется только каталог `nv_disp.cat` из-за добавления ID в `nv_dispi.inf`.
- **Без тестового режима Windows:** `bcdedit /set testsigning on` не используется.
- **Совместимость с античитами:** **Easy Anti-Cheat**, **BattlEye**, **Riot Vanguard**, **Valve Anti-Cheat (CS2)** и **FaceIT** работают штатно, так как загружаемый модуль ядра `nvlddmkm.sys` оригинальный.

---

## Содействие проекту и обратная связь

Если вашей видеокарты ещё нет в списке [поддерживаемых устройств](docs/SUPPORTED_DEVICES.md), откройте [Issue](https://github.com/lnp/OpenFrankenDriver/issues), приложите Hardware ID из Диспетчера устройств и скриншот GPU-Z — добавим поддержку в базу.

---

## Лицензия

Исходный код установщика, SFX-распаковщика, скриптов сборки и база устройств распространяются под лицензией **MIT** ([LICENSE](LICENSE)). Бинарные драйверы NVIDIA являются собственностью NVIDIA Corporation.
