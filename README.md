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
      <td width="224" align="center" valign="middle">
        <img src="assets/kpi_v2_ru.svg" width="212" alt="~77–86s, ~969 MB, 70+ GPU">
      </td>
      <td valign="middle">
        <img src="assets/tag_g1.svg" height="16" align="absmiddle" alt="01 /">&nbsp; Нативный Win32 на Rust: без NVI2, IE/MSHTML и CEF<br>
        <img src="assets/tag_g2.svg" height="16" align="absmiddle" alt="02 /">&nbsp; Без NvApp и телеметрии (_nvtopps DisableLoad=1)<br>
        <img src="assets/tag_g3.svg" height="16" align="absmiddle" alt="03 /">&nbsp; Win32-панель nvcplui.exe без Store и интернета<br>
        <img src="assets/tag_g4.svg" height="16" align="absmiddle" alt="04 /">&nbsp; 70+ карт (RM1457588=1), PhysX, HDAudio, NVPI, 17 игр<br>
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

В **OpenFrankenDriver v2** прослойка `NVI2` и `NVIDIA App` удалены полностью. Многопоточный SFX-распаковщик [`src/sfx_rust`](src/sfx_rust) (`sevenz-turbo`) разворачивает пакет за **~5 секунд**, а нативный установщик [`src/setup_rust`](src/setup_rust) мгновенно находит нужный `.inf` по PCI Hardware ID карты (`nv_dispi.inf`), ставит драйвер напрямую через Windows SetupAPI и `pnputil`, отключает `_nvtopps` (`DisableLoad=1`) и разворачивает автономную Win32-панель `nvcplui.exe`. Всё вместе укладывается в **~77–86 секунд**.

---

## Быстрая установка

1. **Скачайте установщик** по кнопке в шапке или по прямой ссылке: [Яндекс Диск (~969 МБ)](https://disk.yandex.ru/d/Pcw3GemKN-cOfQ).
2. *(При упорной Ошибке 43 или переходе со старых/битых сборок)* Удалите предыдущий драйвер через **DDU (Display Driver Uninstaller)** в безопасном режиме Windows.
3. Запустите `OpenFrankenDriver_v2_Beta_621.40.exe` *(при срабатывании Windows SmartScreen нажмите «Подробнее» -> «Выполнить в любом случае» — пакет подписан локальным сертификатом проекта; отключать проверку подписи драйверов Windows и включать `testsigning` не нужно)*.
4. Распаковка займёт **~5 секунд**, после чего откроется окно установщика:
   - Отметьте нужные компоненты (видеодрайвер + Win32 Панель управления, HD Audio, PhysX, VC++ Runtime, опционально **NVIDIA Profile Inspector v3.0.2.1**).
   - **Рекомендуется при переходе с официального драйвера NVIDIA** отметить галочку **«Чистая установка»**: она удалит прежний драйвер, службы `NVIDIA App`/`NvTelemetry` и кэши шейдеров до привязки нового пакета (если старый драйвер занят системой, установщик сам попросит перезагрузку в конце, доустанавливать драйвер заново после неё не нужно).
   - По умолчанию включена опция **«Запретить перезапись через Windows Update»** — она не даёт Windows Update молча затереть драйвер стоковым (что возвращает Ошибку 43 у мутантов), при этом новые версии OpenFrankenDriver ставятся поверх штатно.
5. Через **~1.5 минуты** видеокарта заработает без Ошибки 43, а классическая **Панель управления NVIDIA** появится в контекстном меню рабочего стола, на рабочем столе и в меню «Пуск».

> **CLI и логи:**
> - Тихая установка: `OpenFrankenDriver_v2_Beta_621.40.exe --silent` (также поддерживаются `--clean`, `--nvpi`, `--no-wu-block`; язык интерфейса выбирается автоматически по Windows или задаётся `--lang=ru` / `--lang=en`).
> - Удаление: **Параметры -> Установленные приложения -> OpenFrankenDriver** или `"C:\Program Files\OpenFrankenDriver\uninstaller.exe" --uninstall` (`--silent` для тихого удаления).
> - Лог установки: `C:\ProgramData\OpenFrankenDriver\setup.log` (резервный — `%TEMP%\OpenFrankenDriver_setup.log`). Подробнее — в [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

---

## Как собрать драйвер самостоятельно

Вы можете взять любой официальный чистый установщик NVIDIA DCH WHQL с [nvidia.com](https://www.nvidia.com/drivers) и собрать собственный пакет OpenFrankenDriver v2 из открытых исходников.

### Способ 1: Автоматическая сборка скриптом (Рекомендуется)

1. Установите зависимости: **Python 3.10+** (`pip install Pillow`), **Rust (`cargo` / `rustc` MSVC)**, **7-Zip**, **Windows 10/11 SDK** (`makecat.exe`, `signtool.exe`) и **Visual Studio Build Tools** (линковщик MSVC).
2. Скачайте чистый драйвер NVIDIA WHQL с сайта NVIDIA.
3. Запустите сборку одной командой:
   ```cmd
   python scripts/build.py --nvidia-exe "путь\к\официальному_драйверу.exe"
   ```

   Скрипт автоматически:
   - Распакует официальный драйвер и удалит конфликтующий `NVPCF`;
   - Внедрит **70+ конфигураций видеокарт-мутантов** из [`data/devices.json`](data/devices.json) с динамическим маппингом INF-секций (`17134` / `26200`) и фиксом Ошибки 43 (`RM1457588=1`);
   - Выполнит **Phase Guard** официальных `.nvi`-фаз и соберёт декларативный `PhysX\physx_manifest.json`;
   - Извлечёт автономную Win32 Панель управления (`nvcplui.exe`) из `Display.Driver\NVCPL\*.appx`;
   - Вырежет скрытую телеметрию (`NvTelemetry64.dll`, `_nvtopps.dll`, `_DisplayDriverRAS.dll`, `nvprofileupdaterplugin.dll`) и **~610 МБ** Linux/WSL2-библиотек (`*.so`, `nvidia-smi` ELF) внутри `Display.Driver` с чисткой INF-ссылок (при необходимости их можно оставить флагом `--keep-wsl`, а `--desktop-only` убирает 42 ноутбучных OEM INF);
   - Пересоберёт и подпишет каталог безопасности `nv_disp.cat` (`CatalogVersion=2`, `SHA256`) со штампом времени RFC3161 DigiCert;
   - Скомпилирует и подпишет [`src/setup_rust`](src/setup_rust), обрежет `NVI2` / `NvApp` / `NvTelemetry` / `ShadowPlay` / `FrameViewSDK`, добавит NVPI и витрину игр, пройдёт **Smoke Check**, соберёт SFX-стаб [`src/sfx_rust`](src/sfx_rust) и проверит финальный `.exe` через `signtool verify /pa`.

---

### Способ 2: Ручная сборка шаг за шагом

1. **Распаковка исходного пакета NVIDIA**:
   Распакуйте официальный `.exe` от NVIDIA через 7-Zip (`7z x "драйвер.exe" -obuild_work -y`).

2. **Патчинг `Display.Driver\nv_dispi.inf`**:
   Выполните `python scripts/inject.py build_work/Display.Driver/nv_dispi.inf` (удаляет ссылки на `nvpcf.inf`, внедряет записи Hardware ID для `[17134]` и `[26200]` из [`data/devices.json`](data/devices.json) и добавляет `HKR,,RM1457588,%REG_DWORD%,1` в `nv_miscBase_addreg__*`).

3. **Сертификат и Win32 Панель управления (`Display.NVCPL`)**:
   - Сгенерируйте сертификат (`powershell -ExecutionPolicy Bypass -File scripts/create_cert.ps1`) и скопируйте `.cer` в `build_work/FrankenDriver/FrankenDriver.cer`;
   - Извлеките `nvcplui.exe`, `nvcpluir.dll`, `NvGpuUtilization.exe`, `nvImage.dll`, `EULA.txt` из `build_work/Display.Driver/NVCPL/*.appx` в `build_work/Display.NVCPL/`, затем удалите `Display.Driver/NVCPL`.

4. **Генерация и подпись каталога безопасности (`nv_disp.cat`)**:
   Предварительно разверните сжатые `.dl_` / `.ex_` / `.sy_` в `Display.Driver` командой `expand`, сформируйте `nv_disp.cdf`, соберите каталог и подпишите с меткой времени DigiCert (после чего удалите временные развёрнутые копии):
   ```cmd
   makecat -v nv_disp.cdf
   signtool sign /f certs/OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 nv_disp.cat
   ```

5. **Сборка нативных Rust-бинарников и монолитного `.exe`**:
   ```cmd
   set RUSTFLAGS=-C target-feature=+crt-static
   cargo build --release --manifest-path src/setup_rust/Cargo.toml
   cargo build --release --manifest-path src/sfx_rust/Cargo.toml
   ```
   Подпишите `setup.exe`, подготовьте `PhysX\physx_manifest.json`, `Showcase` и `package_meta.json` (см. [`scripts/beta_builder.py`](scripts/beta_builder.py)), упакуйте рабочую папку в `payload.7z` (`-m0=LZMA2:d24 -mf=off -mx=4 -ms=on`), допишите заголовок `;!@OFD@!1` к `sfx_stub.exe`, приклейте `payload.7z` и подпишите итоговый `.exe` (подробнее — в [HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) и [ARCHITECTURE.md](docs/ARCHITECTURE.md)).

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
