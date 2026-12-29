<div align="center">

<a href="https://github.com/lnp/OpenFrankenDriver"><img src="assets/header.svg" alt="OpenFrankenDriver" width="100%"></a>

[![Русский](https://img.shields.io/badge/Язык-Русский-1f883d?style=for-the-badge)](#)
[![English](https://img.shields.io/badge/Language-English-0969da?style=for-the-badge)](README_EN.md)

<br>

**Драйвер NVIDIA WHQL с открытым установщиком на Rust для видеокарт-мутантов**

</div>

<!--OFD:GPU_LIST_RU-->
| Подкласс | Поддерживаемые модели (70 конфигураций · [таблица HWID](docs/SUPPORTED_DEVICES.md)) |
| :--- | :--- |
| **— RTX 50 (Blackwell)** | RTX 5090m, RTX 5080m, RTX 5060m |
| **— RTX 40 (Ada)** | RTX 4090m, RTX 4080m, RTX 4070m, RTX 4060m, RTX 4050m |
| **— RTX 30 (Ampere)** | RTX 3080m Ti, RTX 3080m, RTX 3070m Ti, RTX 3070m, RTX 3060 SUPER, RTX 3060m, RTX 3050m Ti, RTX 3050m |
| **— RTX 20 / GTX 16 (Turing)** | RTX 2080 Super, RTX 2080m Super, RTX 2080, RTX 2080m, RTX 2070 Super, RTX 2070, RTX 2070m, RTX 2060, RTX 2050, GTX 1660m Ti |
| **— Workstation / PRO** | RTX PRO 5000 Blackwell, RTX 5000 / 4000 / 3500 / 2000 Ada, RTX A5500m, A5000m, A4500m, A4000m, A3000, A2000m, A1000m, Quadro RTX 3000 |
<!--/OFD:GPU_LIST_RU-->

<div align="center">

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![NVIDIA Driver Version](https://img.shields.io/badge/NVIDIA-621.47%20WHQL-76B900?logo=nvidia)](https://www.nvidia.com)
[![Anti-Cheat Ready](https://img.shields.io/badge/Anti--Cheat-EAC%20%7C%20BattlEye%20%7C%20Vanguard%20%7C%20VAC-success)](docs/ARCHITECTURE.md)
[![Platform](https://img.shields.io/badge/Windows-10%20%7C%2011%20(64--bit)-0078D6?logo=windows)](docs/SUPPORTED_DEVICES.md)
[![Linux](https://img.shields.io/badge/Linux-Ubuntu%2026.10%2B-E95420?logo=ubuntu&logoColor=white)](#linux)

<br>

<a href="https://disk.yandex.ru/d/lODLNMvupoOqmw"><img src="assets/btn_download_v202_ru.svg" alt="Скачать OpenFrankenDriver 621.47 v2 (Яндекс Диск, ~876 МиБ)" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://boosty.to/defrag"><img src="assets/btn_boosty_v3_half.svg" alt="Поддержать проект на Boosty" height="48"></a><a href="https://yoomoney.ru/to/410012971644163"><img src="assets/btn_yoomoney_v3_ru_half.svg" alt="Поддержать через ЮMoney (410012971644163)" height="48"></a>
<br>
<a href="https://disk.yandex.ru/d/Tr1OtMxW69En1Q"><img src="assets/btn_download_v1_ru.svg" alt="Скачать OpenFrankenDriver 621.47 WHQL (v1.1.1 Stable) — Яндекс.Диск" height="48"></a>&nbsp;&nbsp;&nbsp;<a href="https://github.com/lnp/openfrankendriver_v1"><img src="assets/btn_github_v1_flat.svg" alt="OpenFrankenDriver v1 (621.47 WHQL, NVI2) на GitHub" height="48"></a>
<br>
<sub><em><b>v2</b> — основной быстрый нативный установщик на Rust &nbsp;•&nbsp; <b>v1</b> — классический legacy-установщик на NVI2</em></sub>

<br><br>

[**Ключевые преимущества**](#openfrankendriver-v2--инженерная-сводка) • [**Быстрая установка**](#быстрая-установка) • [**Linux / Ubuntu**](#linux) • [**Релизы и Changelog**](https://github.com/lnp/OpenFrankenDriver/releases) • [**Сборка с нуля**](#как-собрать-драйвер-самостоятельно) • [**Видеокарты**](docs/SUPPORTED_DEVICES.md) • [**Архитектура**](docs/ARCHITECTURE.md) • [**Разбор NVI2**](docs/INSTALLER_REVERSE_ENGINEERING.md) • [**Проблемы**](docs/TROUBLESHOOTING.md)

</div>

---

<a id="openfrankendriver-v2--инженерная-сводка"></a>

<p align="center">
  <img src="assets/hero_benefits_v21_ru.svg" alt="OpenFrankenDriver v2 — 6 ключевых преимуществ" width="100%">
</p>

### Почему мы отказались от официального установщика NVIDIA (`NVI2`)

Официальный инсталлятор NVIDIA тянет легаси-стек 2000-х годов вместе с тяжёлым современным блоатом. При установке драйвера он:

- **Теряет 1.5–3 минуты до старта установки:** 32-битный COM-движок (`NVI2.DLL`, `NVI2UI.DLL`) в один поток разбирает все **43 `.inf`-файла** в архиве (свыше 50 МБ, включая 14.8 МБ ноутбучный `nvlti.inf`), строит граф зависимостей `.nvi`-манифестов и разворачивает кэш в `Installer2`. Полный цикл с распаковкой занимает **~4–5 минут**.
- **Использует встроенный Internet Explorer (`MSHTML`):** интерфейс `NVI2UI.DLL` строится вокруг ActiveX-контейнера `AtlAxWin140` / `CLSID_WebBrowser` и подгружает экран прогресса через внешний `iframe` на `gfwsl.geforce.com`.
- **Навязывает `NVIDIA App` и телеметрию:** тащит Chromium (`libcef.dll`), фоновые контейнеры `NvContainer.*`, службы `NvTelemetry` и плагин `_nvtopps`, а классическую Win32 Панель управления прячет за Microsoft Store — из-за чего на урезанных и LTSC-сборках Windows она часто не ставится вообще.

В **OpenFrankenDriver v2** прослойка `NVI2` и `NVIDIA App` удалены полностью. Единый нативный инсталлятор [`src/setup_rust`](src/setup_rust) открывается мгновенно (`< 50 мс`), параллельно в фоне разворачивает `OFB1` Brotli-пакет (стадия `РАСПАКОВКА` прямо в главном окне), мгновенно подбирает оптимальный `.inf` по PCI Hardware ID (`nv_dispi.inf`), нативно доверяет сертификату через `crypt32.dll` (без `certutil.exe`), ставит драйвер напрямую через Windows SetupAPI и `pnputil` (мгновенно перецентрируя окно при смене разрешения и параллельно доустанавливая VC++), отключает `_nvtopps` (`DisableLoad=1`) и разворачивает автономную Win32-панель `nvcplui.exe`. Всё вместе укладывается примерно в **~1.5 минуты**.

---

## Быстрая установка

1. **Скачайте установщик** по кнопке в шапке или по прямой ссылке: <!--OFD:DL_LINK_RU-->[Яндекс Диск (~876 МиБ / 918 МБ)](https://disk.yandex.ru/d/lODLNMvupoOqmw)<!--/OFD:DL_LINK_RU-->.
2. *(При упорной Ошибке 43 или переходе со старых/битых сборок)* Удалите предыдущий драйвер через **DDU (Display Driver Uninstaller)** в безопасном режиме Windows.
3. Запустите `OpenFrankenDriver_v2.0.2_621.47.exe` *(при срабатывании Windows SmartScreen нажмите «Подробнее» -> «Выполнить в любом случае» — пакет подписан локальным сертификатом проекта; отключать проверку подписи драйверов Windows и включать `testsigning` не нужно)*.
4. Главное окно открывается мгновенно (`< 50 мс`), пока в фоне идёт распаковка под Крипером:
   - Отметьте нужные компоненты (видеодрайвер + классическая Панель управления Win32, HD Audio, PhysX, VC++ Runtime, **NVIDIA Profile Inspector v3.0.2.1** — по умолчанию включён).
   - **При переходе с официального драйвера NVIDIA** галочка **«Чистая установка»** включается автоматически по умолчанию (включает `stage` нового INF, остановку служб `NVIDIA App`/`NvTelemetry`, удаление их каталогов, кэшей шейдеров и прежних OEM INF; быстрый прямой апгрейд и `--clean` пропускают медленный 2+ ГБ `/export-driver`, а при необходимости выгрузки старого драйвера ядра установщик сам предложит перезагрузку в конце).
   - По умолчанию включена опция **«Запретить перезапись через Windows Update»** — сохраняет прежние значения политик перед блокировкой и не даёт Windows Update молча затереть драйвер стоковым (возвращаются при снятии галочки или удалении).
   - Опционально доступна галочка **«Режим совместимости с Easy Anti-Cheat (WHQL-каталог)»** (выключена по умолчанию). Обычным играм и большинству игр с античитом она не нужна — без неё установка проходит без предупреждений безопасности драйвера. Включайте, только если игра с античитом (часто при Secure Boot) падает с `Untrusted system file (nvldumdx.dll)` или «DX11/DX12 не поддерживается» — при установке Windows покажет 1 красное окно, нажмите «Всё равно установить».
5. Через **~1.5 минуты** видеокарта заработает без Ошибки 43, а классическая **Панель управления NVIDIA** появится в контекстном меню рабочего стола, на рабочем столе и в меню «Пуск». Временная папка распаковки удаляется автоматически после завершения установки.

> **CLI и логи:**
> - Тихая установка: `OpenFrankenDriver_v2.0.2_621.47.exe --silent` (также `-s`, `/s`, `/q`, `--clean`, `--no-clean` / `--upgrade`, `--nvpi`, `--no-nvpi`, `--allow-wu-drivers` / `/allow-wu-drivers` / `--no-wu-block`, `--no-physx`, `--no-hdaudio`, `--no-nvcpl`, `--no-vcpp`, `--uninstall`, `--verify-installed`, `--lang=ru|en`, `--verify`, `--version`, `--help`, `--log-file <path>`, `--report-json <path>`; возвращает код `3010`, если требуется перезагрузка ядра).
> - Интерактивный режим совместимости с античитами: `--eac-compat` / `/eac-compat` (несовместим с `--silent`, `--uninstall`, `--verify`, `--validate-package` и `--verify-installed`; показывает 1 красное окно безопасности Windows).
> - Проверка и автоматизация (единый `.exe` или распакованный `setup.exe`): `--verify` (проверка CRC32 оверлея `OFB1`), `--dry-run` (симуляция в виртуальной ФС/реестре без изменений ОС), `--validate-package` (включая `--report-json`), `--verify-installed`, `--package-dir <path>`, `--log-file <path>`, `--report-json <path>`.
> - Удаление: **Параметры -> Установленные приложения -> OpenFrankenDriver** или `"%ProgramFiles%\OpenFrankenDriver\uninstaller.exe" --uninstall` (`--silent` для тихого удаления).
> - Лог установки: `%ProgramData%\OpenFrankenDriver\setup.log` (резервный — `%TEMP%\OpenFrankenDriver_setup.log`, либо кнопка **`Копировать лог`** в окне установщика). Подробнее — в [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

---

<a id="linux"></a>

## Работа на Linux (Ubuntu 26.10+ и другие дистрибутивы)

> [!NOTE]
> **Скачивать модифицированный драйвер для Linux не нужно.** В отличие от Windows, на Linux достаточно установить **официальный проприетарный драйвер NVIDIA** из вашего дистрибутива и включить обход проверки VBIOS (`RM1457588=1`) параметром модуля ядра через `modprobe`.

### Пошаговая настройка (на примере Ubuntu 26.10)

1. **Установите официальный проприетарный драйвер NVIDIA** стандартными средствами системы (*Программы и обновления -> Дополнительные драйверы* или `ubuntu-drivers`). **Сразу компьютер НЕ перезагружайте!**
2. **Не перезагружая ПК**, откройте терминал, запишите конфиг `/etc/modprobe.d/99-frankendriver.conf` и пересоберите `initramfs` (одна команда автоматически выберет `dracut` для **Ubuntu 26.10+** либо `update-initramfs` для более ранних сборок Ubuntu / Debian):
   ```bash
   printf 'options nvidia_drm modeset=1\noptions nvidia_drm fbdev=1\noptions nvidia NVreg_PreserveVideoMemoryAllocations=1\noptions nvidia NVreg_RegistryDwords="RM1457588=1;"\n' | sudo tee /etc/modprobe.d/99-frankendriver.conf && if command -v dracut >/dev/null; then sudo dracut -f --regenerate-all; else sudo update-initramfs -u; fi
   ```
3. **Перезагрузите компьютер.**
4. **После перезагрузки** убедитесь, что видеокарта определилась и параметр применился:
   ```bash
   nvidia-smi
   grep RegistryDwords /proc/driver/nvidia/params
   ```
   Вторая команда должна вывести:
   ```text
   RegistryDwords: "RM1457588=1;"
   ```

<details>
<summary>Что делает каждая строка в <code>/etc/modprobe.d/99-frankendriver.conf</code>?</summary>

- `options nvidia NVreg_RegistryDwords="RM1457588=1;"` — включает тот же обход проверки VBIOS для мобильно-десктопных карт-мутантов, что и в Windows-драйвере.
- `options nvidia_drm modeset=1` и `fbdev=1` — включают DRM KMS и фреймбуфер для корректной работы Wayland, X11 и консоли.
- `options nvidia NVreg_PreserveVideoMemoryAllocations=1` — сохраняет содержимое VRAM при переходе в спящий режим.
- Повторная генерация `initramfs` (`dracut` / `update-initramfs`) **до перезагрузки** обязательна, чтобы модуль `nvidia` загрузился уже с этим конфигом на раннем этапе старта системы.

</details>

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
   - Внедрит <!--OFD:MUTANT_GPUS_RU-->**70 конфигураций видеокарт-мутантов**<!--/OFD:MUTANT_GPUS_RU--> из [`data/devices.json`](data/devices.json) с динамическим маппингом INF-секций (5- и 6-значные OS-секции `17134` / `26200` и старше) и фиксом Ошибки 43 (`RM1457588=1`);
   - Выполнит **Phase Guard** официальных `.nvi`-фаз и соберёт декларативный `PhysX\physx_manifest.json`;
   - Извлечёт автономную Win32 Панель управления (`nvcplui.exe`) из `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle`;
   - Вырежет NVI2-остатки (`DisplayDriverExt.dll`, `DisplayDriverExt64.dll`), скрытую телеметрию (`NvTelemetry64.dll`, `_nvtopps.dll`, `_DisplayDriverRAS.dll`, `nvprofileupdaterplugin.dll`, `_NvGSTPlugin.dll`), ноутбучные OEM INF (по умолчанию; `--keep-oem-infs` сохраняет их) и **~610–640 МБ** Linux/WSL2-библиотек (`*.so`, `nvidia-smi` ELF) внутри `Display.Driver` с чисткой INF-ссылок (флаг `--keep-wsl` оставляет WSL2);
   - Пересоберёт и подпишет каталог безопасности `nv_disp.cat` (`CatalogVersion=2`, `SHA256`) со штампом времени RFC3161 (или чисто офлайн без TSA при `--offline`);
   - Скомпилирует и подпишет чистый [`src/setup_rust`](src/setup_rust) (кладя подписанный `uninstaller.exe` в пакет установки, со встроенным экраном анимации распаковки V12, кешем `build_cache/engine/<hash>/` + `--prebuilt-engine`), обрежет `NVI2` / `NvApp` / `NvTelemetry` / `ShadowPlay` / `FrameViewSDK`, добавит NVPI, пройдёт **Smoke Check** (вкл. проверку INF через WDK `infverif.exe` и висячих секций `AddReg`/`Services`/`RegisterDlls`), упакует пакет в `OFB1` (`Brotli q=7`) поверх неподписанного `setup.exe` и проверит финальный `.exe` через `signtool verify /pa`.

---

### Способ 2: Полный релиз и ручная сборка

Для полного релизного прогона (автотесты, пересборка через `--rebuild-engine` или переиспользование кеша движка, проверка пакета и опциональное обновление документации/SVG через `--sync-docs`) используйте [`scripts/release.py`](scripts/release.py), а пошаговые команды ручной сборки (`inject.py`, `makecat`, `signtool`, `cargo build` и упаковка `OFB1` через `ofb_pack.py`) вынесены в единый справочник [HOW_TO_BUILD.md](docs/HOW_TO_BUILD.md) и [ARCHITECTURE.md](docs/ARCHITECTURE.md).

---

## Целостность и безопасность

- **Нет патченных бинарников ядра:** `nvlddmkm.sys` и системные библиотеки NVIDIA (DirectX, Vulkan, CUDA, OpenCL) не изменяются и сохраняют заводскую встроенную подпись Microsoft/NVIDIA WHQL. Сертификатом проекта подписываются пересобранный каталог `nv_disp.cat` (из-за добавленных ID в `nv_dispi.inf`), нативный установщик `setup.exe` и итоговый монолитный `.exe`.
- **Без тестового режима Windows:** `bcdedit /set testsigning on` не используется.
- **Совместимость с античитами:** **Easy Anti-Cheat**, **BattlEye**, **Riot Vanguard**, **Valve Anti-Cheat (CS2)** и **FaceIT** в большинстве игр работают по умолчанию, так как загружаемый модуль ядра `nvlddmkm.sys` и пользовательские библиотеки оригинальные. Для игр со строгими проверками каталога подписи (часто при Secure Boot), которые блокируют `nvldumdx.dll`, в установщике есть опциональный режим `--eac-compat` с оригинальным WHQL-каталогом (подробнее — в [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md#4-игры-вылетают-или-падают-на-античите)).

---

## Содействие проекту и обратная связь

- **Если вашей видеокарты ещё нет в [списке поддерживаемых](docs/SUPPORTED_DEVICES.md):** откройте [Issue](https://github.com/lnp/OpenFrankenDriver/issues), приложите скриншот **GPU-Z** и точный **Hardware ID** — его можно в один клик скопировать кнопкой **`Копировать лог`** в шапке установщика (строка `HWIDs: ...`) или взять из Диспетчера устройств.
- **Если возникла ошибка при установке или в работе драйвера:** откройте [Issue](https://github.com/lnp/OpenFrankenDriver/issues) и вставьте лог из буфера обмена по кнопке **`Копировать лог`** в окне установщика *(или приложите файл `%ProgramData%\OpenFrankenDriver\setup.log`)*. Подробнее — в [TROUBLESHOOTING.md](docs/TROUBLESHOOTING.md).

---

## Лицензия

Исходный код установщика (со встроенным OFB1-распаковщиком), скриптов сборки и база устройств распространяются под лицензией **MIT** ([LICENSE](LICENSE)). Бинарные драйверы NVIDIA являются собственностью NVIDIA Corporation.
