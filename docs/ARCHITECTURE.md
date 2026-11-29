# Архитектура OpenFrankenDriver v2

OpenFrankenDriver v2 — полностью нативный пакет установки модифицированных драйверов NVIDIA для видеокарт-мутантов (laptop-on-desktop сборок). Вся цепочка доставки и установки построена на собственном открытом коде на **Rust + Win32 SetupAPI**, без `NVI2.DLL`, 32-битного COM-инсталлятора NVIDIA и компонента `NVIDIA App`.

---

## 1. Обзор пайплайна

```text
  Официальный WHQL-драйвер NVIDIA (.exe)
                 |
                 v
     [1] scripts/inject.py (INF)
         - Удаление NVPCF
         - Динамический маппинг SectionXXX для [17134] и [26200]
         - Внедрение 70+ конфигураций из data/devices.json
         - Инъекция HKR,,RM1457588,%REG_DWORD%,1 (обход Error 43)
                 |
                 v
     [2] scripts/beta_builder.py + scripts/build.py
         - NVI Phase Guard (проверка новых фаз официальных .nvi)
         - Генерация декларативного PhysX/physx_manifest.json
         - Распаковка автономной Win32 NVCPL из NVCPL\*.appx
         - Вырезание NVI2, NvApp, ShadowPlay, Telemetry, FrameViewSDK + чистка Display.Driver (NvTelemetry64, _nvtopps, _DisplayDriverRAS, nvprofileupdaterplugin, WSL2 .so)
         - Сборка и RFC3161-подпись nv_disp.cat (CatalogVersion=2, SHA256)
                 |
                 v
     [3] Компиляция Rust-бинарников (static CRT)
         - setup.exe (src/setup_rust) -> подпись Authenticode
         - sfx_stub.exe (src/sfx_rust) + ;!@OFD@!1 + payload.7z -> подпись Authenticode
```

---

## 2. База устройств и динамический резолвер (`scripts/inject.py`)

NVIDIA меняет внутренние номера секций (`Section005`, `Section011` и т.д.) между версиями драйверов и ветками ОС.

1. В [`data/devices.json`](../data/devices.json) хранятся эталонные донорские Hardware ID (`section_templates`) и 70+ целевых ID мутантов.
2. Скрипт сканирует оригинальный `nv_dispi.inf` на наличие донорских ID в секциях:
   - `[NVIDIA_Devices.NTamd64.10.0...17134]` (Windows 10 / 11 до 24H2)
   - `[NVIDIA_Devices.NTamd64.10.0...26200]` (Windows 11 24H2 и новее)
3. Автоматически перенаправляет записи мутантов на актуальные `SectionXXX` конкретного выпуска и добавляет `HKR,,RM1457588,%REG_DWORD%,1` только в задействованные `nv_miscBase_addreg__XX`.
4. Удаляет ссылки на ноутбучный контроллер питания платформы `nvpcf.inf`.

---

## 3. Сертификат и сохранность ядра WHQL (`nvlddmkm.sys`)

- **Подпись драйвера:** При модификации `nv_dispi.inf` штатная подпись `nv_disp.cat` перестаёт совпадать с INF. Скрипт сборки предварительно разворачивает сжатые библиотеки (`.dl_` / `.ex_` / `.sy_`), пересобирает каталог через `makecat.exe` и подписывает `nv_disp.cat` с меткой времени DigiCert RFC3161.
- **Нетронутый бинарник ядра:** `nvlddmkm.sys`, а также пользовательские компоненты DirectX, Vulkan, CUDA и OpenCL не изменяются и сохраняют встроенную подпись Microsoft/NVIDIA WHQL. Тестовый режим Windows (`testsigning`) не используется, античиты (Easy Anti-Cheat, BattlEye, Riot Vanguard, VAC, FaceIT) работают без ограничений.
- **Хранилище сертификатов:** На этапе установки `setup.exe` импортирует `FrankenDriver\FrankenDriver.cer` через `certutil -addstore -f` в `Root`, `CA` и `TrustedPublisher`, благодаря чему PnP устанавливает модифицированный INF без блокировок Windows и без красных окон безопасности.

---

## 4. Нативный SFX-распаковщик (`src/sfx_rust`)

[`src/sfx_rust`](../src/sfx_rust) полностью заменяет проприетарный `7zSD`-распаковщик NVIDIA (`PackageLauncher.exe`):

- **Многопоточная распаковка:** Использует крейт `sevenz-turbo` для параллельного декодирования блоков `LZMA2` (распаковка ~969 МБ занимает ~5 секунд против 30+ секунд у однопоточного стаба).
- **Метаданные OFD:** Читает маркер `;!@OFD@!1` (версия драйвера и каталог распаковки `C:\NVIDIA\OpenFrankenDriver\<ver>`), не модифицирует PE-таблицы ресурсов и сохраняет полную совместимость с цифровой подписью Authenticode.
- **Чистый Win32 UI + CLI:** Отрисовывается через нативный Win32 GDI/GDI+ с поддержкой DPI-масштабирования; при передаче `--silent` / `-s` / `/silent` выполняет тихую распаковку и пробрасывает аргументы в `setup.exe`.

---

## 5. Нативный установщик и деинсталлятор (`src/setup_rust`)

[`src/setup_rust`](../src/setup_rust) выполняет полный цикл установки и удаления напрямую через Win32 API, `SetupAPI` и `pnputil.exe`:

| Модуль | Ответственность |
| --- | --- |
| [`main.rs`](../src/setup_rust/src/main.rs) | Точка входа, Single-Instance Mutex, локализация (`--lang=ru|en`), разбор CLI-ключей (`--silent`, `--clean`, `--nvpi`, `--no-wu-block`, `--uninstall`) |
| [`i18n.rs`](../src/setup_rust/src/i18n.rs) | Автоопределение языка интерфейса (`GetUserDefaultUILanguage`) и перевод строк RU/EN |
| [`installer.rs`](../src/setup_rust/src/installer.rs) | 10-шаговый пайплайн установки и безопасная чистка OEM INF после stage нового пакета |
| [`gpu.rs`](../src/setup_rust/src/gpu.rs) | Выбор подходящего INF через Hardware ID видеокарты (`select_display_inf`), обнаружение OEM INF и системных параметров |
| [`physx_manifest.rs`](../src/setup_rust/src/physx_manifest.rs) | Декларативная установка и удаление PhysX-библиотек и веток реестра `x86`/`x64` из `physx_manifest.json` |
| [`win32.rs`](../src/setup_rust/src/win32.rs) | Работа с реестром (`RegView::Native64`/`Wow32`), SetupAPI (проверка статуса devnode, чистка фантомных/зависших устройств, включение MSI-прерываний), службы и логирование в `C:\ProgramData\OpenFrankenDriver\setup.log` |
| [`shortcut.rs`](../src/setup_rust/src/shortcut.rs) | Создание и очистка `.lnk`-ярлыков через COM `IShellLinkW` |
| [`slides.rs`](../src/setup_rust/src/slides.rs) | Загрузка и перемешивание витрины 17 игр из `Showcase\showcase.json` |
| [`ui.rs`](../src/setup_rust/src/ui.rs) | Окно мастера установки (Win32 GDI+, кастомные контролы, живой лог и витрина игр) |

### Порядок шагов установки (`installer::run_install`)

1. Проверка безопасного режима Windows (блокировка при Safe Mode), остановка `nvcplui.exe`, `NvGpuUtilization.exe` и `nvidiaProfileInspector.exe`, а в режиме **Чистой установки** — предварительная зачистка служб `NVDisplayContainer`/`NVIDIA App`/`NvTelemetry`, папок и реестра NVIDIA (старые `oem*.inf` в `DriverStore` не трогаются до успешного stage нового INF).
2. Установка `FrankenDriver\FrankenDriver.cer` в системные хранилища сертификатов (`Root`, `CA`, `TrustedPublisher`; ошибка `Root` или `TrustedPublisher` останавливает установку с точной диагностикой).
3. Предварительная настройка политик до запуска PnP: `DisableLoad=1` для плагинов контейнера (`_nvtopps`, `_DisplayDriverRAS`, `NvProfileUpdaterPlugin`), защита от перезаписи через Windows Update (`ExcludeWUDriversInQualityUpdate=1`, `SearchOrderConfig=0`) и флаги `NVTweak` (`EnableNvcplUIOnDCH`, подавление `DeleteControlPanelClient`).
4. Удаление конфликтующих Store AppX-пакетов `NVIDIAControlPanel` и старого MSI-пакета PhysX.
5. Сначала проверка/staging видеодрайвера в DriverStore (`pnputil /add-driver <inf>`), затем чистка старых OEM INF (`Clean Install` удаляет Display/Audio/PPC; обычное обновление удаляет прежние Display OEM INF для защиты от перепривязки на WHQL) и финальная установка `pnputil /add-driver <inf> /install` (при ошибке — автоматический откат добавленного OEM INF).
7. Обновление `NGXCore` (`nvngx_update.exe -forced_update` с жёстким таймаутом 4 секунды), проверка режима прерываний MSI, удаление зависших корневых устройств (`ROOT\NVMODULETRACKER`, `ROOT\NVVHCI`) и подтверждение рабочего статуса устройства (с немедленным откатом OEM INF при обнаружении Error 43 / Code 52).
8. Установка `HDAudio\nvhda.inf`, USB-C контроллера `PPC\nvppc.inf` (только при наличии VirtualLink RTX 20xx на шине PCI), декларативное развёртывание `PhysX` через `physx_manifest.json`, опциональная установка **NVIDIA Profile Inspector v3.0.2.1** и при необходимости **VC++ Redistributable 2015–2022 (`x64`/`x86`)**.
9. Копирование `C:\Program Files\OpenFrankenDriver\uninstaller.exe` и регистрация в «Установленных приложениях» Windows (`HKLM\...\Uninstall\OpenFrankenDriver`).
10. Деплой автономной Win32 Панели управления NVIDIA (`nvcplui.exe`, `nvcpluir.dll`, `nvImage.dll`, `NvGpuUtilization.exe`, `EULA.txt`) строго в финале установки, регистрация контекстного меню рабочего стола, ярлыков и запуск `NVDisplay.ContainerLocalSystem`.

---

## 6. Автономная Win32 Панель управления (`Display.NVCPL`)

Современные DCH-драйверы по умолчанию не содержат классической Win32-панели управления и устанавливают её только через Microsoft Store. На урезанных сборках Windows / LTSC без Store панель управления отсутствует полностью.

Сборка извлекает Win32-бинари из `Display.Driver\NVCPL\*.appx`, а `setup.exe` разворачивает их напрямую в `C:\Program Files\NVIDIA Corporation\Control Panel Client\`, прописывает `App Paths`, пункт контекстного меню рабочего стола и ярлыки на рабочем столе и в меню «Пуск».
