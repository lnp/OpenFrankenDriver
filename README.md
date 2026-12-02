<div align="center">

[![Русский](https://img.shields.io/badge/Язык-Русский-1f883d?style=for-the-badge)](#)
[![English](https://img.shields.io/badge/Language-English-0969da?style=for-the-badge)](README_EN.md)

<br>

<a href="https://github.com/lnp/OpenFrankenDriver"><img src="assets/header.svg" alt="OpenFrankenDriver" width="100%"></a>
<br>

**Открытый нативный драйвер NVIDIA с установщиком на Rust для мобильно-десктопных видеокарт-мутантов**  
*(RTX 4070m, RTX 4060m, RTX 3070m, RTX 3060m, RTX 2060m, GTX 1660m и ещё 64 конфигурации на чипах AD106/GA104/GA106/TU106)*

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![NVIDIA Driver Version](https://img.shields.io/badge/NVIDIA-621.40%20WHQL-76B900?logo=nvidia)](https://www.nvidia.com)
[![Anti-Cheat Ready](https://img.shields.io/badge/Anti--Cheat-EAC%20%7C%20BattlEye%20%7C%20Vanguard%20%7C%20VAC-success)](docs/ARCHITECTURE.md)
[![Platform](https://img.shields.io/badge/Windows-10%20%7C%2011%20(64--bit)-0078D6?logo=windows)](docs/SUPPORTED_DEVICES.md)

<br>

<a href="https://disk.yandex.ru/d/hukdz2y3uE8GzQ"><img src="assets/btn_download_ru.svg" alt="Скачать OpenFrankenDriver 621.40 v2 Beta (Яндекс Диск, ~809 МиБ)" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://boosty.to/defrag"><img src="assets/btn_boosty.svg" alt="Поддержать проект на Boosty" height="48"></a>
<br>
<a href="https://disk.yandex.ru/d/Tr1OtMxW69En1Q"><img src="assets/btn_download_v1_ru.svg" alt="Скачать OpenFrankenDriver 621.47 WHQL (v1.1.1) — Яндекс.Диск" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://github.com/lnp/openfrankendriver_v1"><img src="assets/btn_github_v1.svg" alt="OpenFrankenDriver v1 (621.47 WHQL, NVI2) на GitHub" height="48"></a>

<br><br>

[**Ключевые возможности**](#openfrankendriver-v2--инженерная-сводка) • [**Быстрая установка**](#быстрая-установка) • [**Релизы и Changelog**](https://github.com/lnp/OpenFrankenDriver/releases) • [**Сборка с нуля**](#как-собрать-драйвер-самостоятельно) • [**Видеокарты**](docs/SUPPORTED_DEVICES.md) • [**Архитектура**](docs/ARCHITECTURE.md) • [**Разбор NVI2**](docs/INSTALLER_REVERSE_ENGINEERING.md) • [**Проблемы**](docs/TROUBLESHOOTING.md)

</div>

---

## OpenFrankenDriver v2 — инженерная сводка

<table>
  <tbody>
    <tr>
      <td width="224" align="center" valign="middle">
        <img src="assets/kpi_v2_ru.svg" width="212" alt="~77–86s, ~809 MiB, 70 GPU">
      </td>
      <td valign="middle">
        <img src="assets/tag_g1.svg" height="16" align="absmiddle" alt="01 /">&nbsp; Нативный Win32 на Rust: без NVI2, IE/MSHTML и CEF<br>
        <img src="assets/tag_g2.svg" height="16" align="absmiddle" alt="02 /">&nbsp; Без NvApp и телеметрии (_nvtopps DisableLoad=1)<br>
        <img src="assets/tag_g3.svg" height="16" align="absmiddle" alt="03 /">&nbsp; Win32-панель nvcplui.exe без Store и интернета<br>
        <img src="assets/tag_g4.svg" height="16" align="absmiddle" alt="04 /">&nbsp; 70 карт (RM1457588=1), PhysX, HDAudio, NVPI, 17 игр<br>
        <img src="assets/tag_g5.svg" height="16" align="absmiddle" alt="05 /">&nbsp; Нетронутый nvlddmkm.sys (EAC/Vanguard) + --uninstall
      </td>
    </tr>
    <tr>
      <td width="224" align="center" valign="middle">
        <img src="assets/kpi_nvi2_ru.svg" width="212" alt="~4–5 мин, 43 .inf, x86 COM">
      </td>
      <td valign="middle">
        <img src="assets/tag_r1.svg" height="16" align="absmiddle" alt="01 /">&nbsp; 32-bit COM (NVI2.DLL): кэш Installer2, фриз старта<br>
        <img src="assets/tag_r2.svg" height="16" align="absmiddle" alt="02 /">&nbsp; Встроенный IE (MSHTML) и iframe gfwsl.geforce.com<br>
        <img src="assets/tag_r3.svg" height="16" align="absmiddle" alt="03 /">&nbsp; Тянет NVIDIA App (libcef.dll) и NvTelemetry<br>
        <img src="assets/tag_r4.svg" height="16" align="absmiddle" alt="04 /">&nbsp; 1-поточный перебор 43 INF (&gt; 50 МБ) до setup
      </td>
    </tr>
  </tbody>
</table>

### Почему мы отказались от официального установщика NVIDIA (`NVI2`)

Официальный инсталлятор NVIDIA тянет легаси-стек 2000-х годов вместе с тяжёлым современным блоатом. При установке драйвера он:

- **Теряет 1.5–3 минуты до старта установки:** 32-битный COM-движок (`NVI2.DLL`, `NVI2UI.DLL`) в один поток разбирает все **43 `.inf`-файла** в архиве (свыше 50 МБ, включая 14.8 МБ ноутбучный `nvlti.inf`), строит граф зависимостей `.nvi`-манифестов и разворачивает кэш в `Installer2`. Полный цикл с распаковкой занимает **~4–5 минут**.
- **Использует встроенный Internet Explorer (`MSHTML`):** интерфейс `NVI2UI.DLL` строится вокруг ActiveX-контейнера `AtlAxWin140` / `CLSID_WebBrowser` и подгружает экран прогресса через внешний `iframe` на `gfwsl.geforce.com`.
- **Навязывает `NVIDIA App` и телеметрию:** тащит Chromium (`libcef.dll`), фоновые контейнеры `NvContainer.*`, службы `NvTelemetry` и плагин `_nvtopps`, а классическую Win32 Панель управления прячет за Microsoft Store — из-за чего на урезанных и LTSC-сборках Windows она часто не ставится вообще.

В **OpenFrankenDriver v2** прослойка `NVI2` и `NVIDIA App` удалены полностью. Многопоточный SFX-распаковщик [`src/sfx_rust`](src/sfx_rust) (`sevenz-turbo`) разворачивает пакет за **~5–9 секунд**, а нативный установщик [`src/setup_rust`](src/setup_rust) мгновенно подбирает оптимальный `.inf` по PCI Hardware ID (`nv_dispi.inf` или OEM-профиль с точным `&SUBSYS_`), ставит драйвер напрямую через Windows SetupAPI и `pnputil`, отключает `_nvtopps` (`DisableLoad=1`) и разворачивает автономную Win32-панель `nvcplui.exe`. Всё вместе укладывается в **~77–86 секунд**.

---

## Быстрая установка

1. **Скачайте установщик** по кнопке в шапке или по прямой ссылке: [Яндекс Диск (~809 МиБ / 849 МБ)](https://disk.yandex.ru/d/hukdz2y3uE8GzQ).
2. *(При упорной Ошибке 43 или переходе со старых/битых сборок)* Удалите предыдущий драйвер через **DDU (Display Driver Uninstaller)** в безопасном режиме Windows.
3. Запустите `OpenFrankenDriver_v2_Beta_621.40.exe` *(при срабатывании Windows SmartScreen нажмите «Подробнее» -> «Выполнить в любом случае» — пакет подписан локальным сертификатом проекта; отключать проверку подписи драйверов Windows и включать `testsigning` не нужно)*.
4. Распаковка займёт **~5–9 секунд**, после чего откроется окно установщика:
   - Отметьте нужные компоненты (видеодрайвер + классическая Панель управления Win32, HD Audio, PhysX, VC++ Runtime, **NVIDIA Profile Inspector v3.0.2.1** — по умолчанию включён).
   - **Рекомендуется при переходе с официального драйвера NVIDIA** отметить галочку **«Чистая установка»**: она остановит фоновые службы `NVIDIA App`/`NvTelemetry`, удалит их каталоги, кэши шейдеров и прежние OEM INF после проверки и резервного экспорта текущего драйвера (`pnputil /export-driver`) для отката (если старый драйвер занят системой, установщик сам попросит перезагрузку в конце).
   - По умолчанию включена опция **«Запретить перезапись через Windows Update»** — сохраняет прежние значения политик перед блокировкой и не даёт Windows Update молча затереть драйвер стоковым (возвращаются при снятии галочки или удалении).
5. Через **~1.5 минуты** видеокарта заработает без Ошибки 43, а классическая **Панель управления NVIDIA** появится в контекстном меню рабочего стола, на рабочем столе и в меню «Пуск». Временная папка распаковки удаляется автоматически после завершения установки.

> **CLI и логи:**
> - Тихая установка: `OpenFrankenDriver_v2_Beta_621.40.exe --silent` (также `/s`, `/q`, `--clean`, `--nvpi`, `--no-nvpi`, `--no-wu-block`, `--no-physx`, `--no-hdaudio`, `--no-nvcpl`, `--no-vcpp`, `--lang=ru|en`, `--verify`, `--version`, `--help`; возвращает код `3010`, если требуется перезагрузка).
> - Проверка и автоматизация (`setup.exe`): `--dry-run` (симуляция в виртуальной ФС/реестре без изменений ОС), `--validate-package`, `--verify-installed`, `--package-dir <path>`, `--log-file <path>`, `--report-json <path>`.
> - Удаление: **Параметры -> Установленные приложения -> OpenFrankenDriver** или `"%ProgramFiles%\OpenFrankenDriver\uninstaller.exe" --uninstall` (`--silent` для тихого удаления).
> - Лог установки: `%ProgramData%\OpenFrankenDriver\setup.log` (резервный — `%TEMP%\OpenFrankenDriver_setup.log`, либо кнопка **`Copy log`** в окне установщика). Подробнее — в [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

---

## Как собрать драйвер самостоятельно

Вы можете взять любой официальный чистый установщик NVIDIA DCH WHQL с [nvidia.com](https://www.nvidia.com/drivers) и собрать собственный пакет OpenFrankenDriver v2 из открытых исходников.

### Способ 1: Автоматическая сборка скриптом (Рекомендуется)

1. Установите зависимости: **Python 3.10+** (только стандартная библиотека Python — `Pillow` не требуется), **Rust (`cargo` / `rustc` MSVC)**, **7-Zip**, **Windows 10/11 SDK** (`rc.exe`, `makecat.exe`, `signtool.exe`) и **Visual Studio Build Tools** (линковщик MSVC).
2. Скачайте чистый драйвер NVIDIA WHQL с сайта NVIDIA.
3. Запустите сборку одной командой *(при первом запуске без готового сертификата откройте консоль от имени Администратора, чтобы `certutil` установил его в доверенные хранилища)*:
   ```cmd
   python scripts/build.py --nvidia-exe "путь\к\официальному_драйверу.exe"
   ```

   Скрипт автоматически:
   - Распакует официальный драйвер и удалит конфликтующие `CopyINF` (`nvpcf.inf`, `nvppc.inf`) из `Display.Driver\*.inf`;
   - Внедрит **70 конфигураций видеокарт-мутантов** из [`data/devices.json`](data/devices.json) с динамическим маппингом INF-секций (5- и 6-значные OS-секции `17134` / `26200` и старше) и фиксом Ошибки 43 (`RM1457588=1`);
   - Выполнит **Phase Guard** официальных `.nvi`-фаз и соберёт декларативный `PhysX\physx_manifest.json`;
   - Извлечёт автономную Win32 Панель управления (`nvcplui.exe`) из `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle`;
   - Вырежет NVI2-остатки (`DisplayDriverExt.dll`, `DisplayDriverExt64.dll`), скрытую телеметрию (`NvTelemetry64.dll`, `_nvtopps.dll`, `_DisplayDriverRAS.dll`, `nvprofileupdaterplugin.dll`), ноутбучные OEM INF (по умолчанию; `--keep-oem-infs` сохраняет их) и **~610 МБ** Linux/WSL2-библиотек (`*.so`, `nvidia-smi` ELF) внутри `Display.Driver` с чисткой INF-ссылок (флаг `--keep-wsl` оставляет WSL2);
   - Пересоберёт и подпишет каталог безопасности `nv_disp.cat` (`CatalogVersion=2`, `SHA256`) со штампом времени RFC3161 (или чисто офлайн без TSA при `--offline`);
   - Скомпилирует и подпишет [`src/setup_rust`](src/setup_rust) с запечённым V12+ ASCII/Braille Showcase (`data/showcase_v12.bin`, быстрый DIBSection-рендерер, кеш `build_cache/engine/<hash>/` + `--prebuilt-engine`), обрежет `NVI2` / `NvApp` / `NvTelemetry` / `ShadowPlay` / `FrameViewSDK`, добавит NVPI, пройдёт **Smoke Check** (вкл. проверку INF через WDK `infverif.exe` и висячих секций `AddReg`/`Services`/`RegisterDlls`), соберёт SFX-стаб [`src/sfx_rust`](src/sfx_rust) и проверит финальный `.exe` через `signtool verify /pa`.

---

### Способ 2: Ручная сборка шаг за шагом

> Для воспроизведения полного пакета без пропусков рекомендуется [`scripts/build.py`](scripts/build.py), так как ручная сборка требует генерации `nv_disp.cdf`, `physx_manifest.json`, `Showcase` и подписи всех артефактов. Ниже приведены ключевые команды этапов (подробности в [HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md)):

1. **Распаковка исходного пакета NVIDIA**:
   ```cmd
   7z x "драйвер.exe" -obuild_work -y
   ```
2. **Патчинг `Display.Driver\nv_dispi.inf`**:
   ```cmd
   python scripts/inject.py build_work/Display.Driver/nv_dispi.inf
   ```
3. **Сертификат и Win32 Панель управления (`Display.NVCPL`)**:
   - Сгенерируйте сертификат (`powershell -ExecutionPolicy Bypass -File scripts/create_cert.ps1`) и скопируйте `.cer` в `build_work/FrankenDriver/FrankenDriver.cer`;
   - Извлеките `nvcplui.exe`, `nvcpluir.dll`, `NvGpuUtilization.exe`, `nvImage.dll`, `EULA.txt` из `build_work/Display.Driver/NVCPL/*.appx` в `build_work/Display.NVCPL/`, затем удалите `Display.Driver/NVCPL`.
4. **Генерация и подпись каталога безопасности (`build_work\Display.Driver\nv_disp.cat`)**:
   Разверните сжатые `.dl_` / `.ex_` / `.sy_` в `build_work\Display.Driver` через `expand`, создайте `nv_disp.cdf` (`[CatalogHeader]` `CatalogVersion=2` + `<HASH>tag=relpath` для всех файлов `Display.Driver`), соберите и подпишите каталог, затем удалите `nv_disp.cdf` и временные файлы:
   ```cmd
   pushd build_work\Display.Driver
   makecat -v nv_disp.cdf
   signtool sign /f ..\..\certs\OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 nv_disp.cat
   popd
   ```
5. **Сборка нативных Rust-бинарников и монолитного `.exe`**:
   ```cmd
   set RUSTFLAGS=-C target-feature=+crt-static
   cargo build --release --manifest-path src/Cargo.toml -p open_franken_setup -p open_franken_sfx
   ```
   Подпишите `setup.exe`, подготовьте `PhysX\physx_manifest.json`, `NVProfileInspector`, `Showcase` и `package_meta.json` (см. [`scripts/beta_builder.py`](scripts/beta_builder.py)), упакуйте рабочую папку в `payload.7z` (`-m0=LZMA2:d24 -mf=off -mx=4 -ms=on -mmt=16`), допишите к `sfx_stub.exe` блок метаданных (`;!@OFD@!1` ... `version=<ver>` ... `install_dir=...` ... `;!@OFD_END@!`), приклейте `payload.7z` и подпишите итоговый `.exe` (подробнее — в [HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) и [ARCHITECTURE.md](docs/ARCHITECTURE.md)).

---

## Целостность и безопасность

- **Нет патченных бинарников ядра:** `nvlddmkm.sys` и системные библиотеки NVIDIA (DirectX, Vulkan, CUDA, OpenCL) не изменяются и сохраняют заводскую встроенную подпись Microsoft/NVIDIA WHQL. Сертификатом проекта подписываются пересобранный каталог `nv_disp.cat` (из-за добавленных ID в `nv_dispi.inf`), нативный установщик `setup.exe` и итоговый монолитный `.exe`.
- **Без тестового режима Windows:** `bcdedit /set testsigning on` не используется.
- **Совместимость с античитами:** **Easy Anti-Cheat**, **BattlEye**, **Riot Vanguard**, **Valve Anti-Cheat (CS2)** и **FaceIT** работают штатно, так как загружаемый модуль ядра `nvlddmkm.sys` оригинальный.

---

## Содействие проекту и обратная связь

Если вашей видеокарты ещё нет в списке [поддерживаемых устройств](docs/SUPPORTED_DEVICES.md), откройте [Issue](https://github.com/lnp/OpenFrankenDriver/issues), приложите Hardware ID из Диспетчера устройств и скриншот GPU-Z — добавим поддержку в базу.

---

## Лицензия

Исходный код установщика, SFX-распаковщика, скриптов сборки и база устройств распространяются под лицензией **MIT** ([LICENSE](LICENSE)). Бинарные драйверы NVIDIA являются собственностью NVIDIA Corporation.
