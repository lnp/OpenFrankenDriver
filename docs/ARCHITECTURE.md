# Архитектура OpenFrankenDriver v2

OpenFrankenDriver v2 — полностью нативный пакет установки модифицированных драйверов NVIDIA для видеокарт-мутантов (laptop-on-desktop сборок). Вся цепочка доставки и установки построена на собственном открытом коде на **Rust + Win32 SetupAPI**, без `NVI2.DLL`, 32-битного COM-инсталлятора NVIDIA и компонента `NVIDIA App`.

---

## 1. Обзор пайплайна

```text
  Официальный WHQL-драйвер NVIDIA (.exe)
                 |
                 v
     [1] scripts/inject.py (INF)
         - Автодетекция кодировки (UTF-16LE / latin1) и удаление NVPCF
         - Динамический маппинг SectionXXX для всех [NVIDIA_Devices.NTamd64.10.0...*] + FALLBACK_DONORS
         - Внедрение 70+ конфигураций из data/devices.json
         - Инъекция HKR,,RM1457588,%REG_DWORD%,1 (обход Error 43)
                 |
                 v
     [2] scripts/beta_builder.py + scripts/build.py
         - NVI Phase Guard (проверка новых фаз официальных .nvi)
         - Генерация декларативного PhysX/physx_manifest.json
         - Распаковка автономной Win32 NVCPL из NVCPL\*.appx
         - Вырезание NVI2, NvApp, ShadowPlay, Telemetry, FrameViewSDK + чистка Display.Driver (NvTelemetry64, _nvtopps, _DisplayDriverRAS, nvprofileupdaterplugin, WSL2 .so)
         - Сборка и RFC3161-подпись nv_disp.cat (CatalogVersion=2, SHA256, try/finally очистка временных файлов)
         - Pre-pack Smoke Check (INF SourceDisksFiles, CopyFiles, CatalogFile у всех Display.Driver/*.inf, витрина игр)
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
2. Скрипт динамически находит все таблицы `[NVIDIA_Devices.NTamd64.10.0...*]` в оригинальном `nv_dispi.inf` (`17134`, `26200` и будущие билды Windows) и ищет донорские ID с резервной таблицей `FALLBACK_DONORS` на случай переименования или вывода старых SKU.
3. Автоматически перенаправляет записи мутантов на актуальные `SectionXXX` конкретного выпуска и добавляет `HKR,,RM1457588,%REG_DWORD%,1` только в задействованные `nv_miscBase_addreg__XX`.
4. Удаляет ссылки на ноутбучный контроллер питания платформы `nvpcf.inf` и сохраняет исходную кодировку INF (UTF-16LE или `latin1`).

---

## 3. Сертификат и сохранность ядра WHQL (`nvlddmkm.sys`)

- **Подпись драйвера:** При модификации `nv_dispi.inf` штатная подпись `nv_disp.cat` перестаёт совпадать с INF. Скрипт сборки предварительно разворачивает сжатые библиотеки (`.dl_` / `.ex_` / `.sy_`), пересобирает каталог через `makecat.exe` и подписывает `nv_disp.cat` с меткой времени DigiCert RFC3161.
- **Нетронутый бинарник ядра:** `nvlddmkm.sys`, а также пользовательские компоненты DirectX, Vulkan, CUDA и OpenCL не изменяются и сохраняют встроенную подпись Microsoft/NVIDIA WHQL. Тестовый режим Windows (`testsigning`) не используется, античиты (Easy Anti-Cheat, BattlEye, Riot Vanguard, VAC, FaceIT) работают без ограничений.
- **Хранилище сертификатов:** На этапе установки `setup.exe` импортирует `FrankenDriver\FrankenDriver.cer` через `certutil -addstore -f` в `Root`, `CA` и `TrustedPublisher`, благодаря чему PnP устанавливает модифицированный INF без блокировок Windows и без красных окон безопасности.

---

## 4. Нативный SFX-распаковщик (`src/sfx_rust`)

[`src/sfx_rust`](../src/sfx_rust) полностью заменяет проприетарный `7zSD`-распаковщик NVIDIA (`PackageLauncher.exe`):

- **Многопоточная распаковка:** Использует крейт `sevenz-turbo` для параллельного декодирования блоков `LZMA2` (распаковка ~840 МБ занимает ~5–9 секунд против 30+ секунд у однопоточного стаба).
- **Метаданные OFD:** Читает маркер `;!@OFD@!1` (версия драйвера и каталог распаковки `%SystemDrive%\NVIDIA\OpenFrankenDriver\<ver>` с динамическим раскрытием системного диска), не модифицирует PE-таблицы ресурсов и сохраняет полную совместимость с цифровой подписью Authenticode.
- **Защита от параллельного запуска:** Перед распаковкой проверяет `Local\OpenFrankenDriver_SetupMutex` и удерживает `Local\OpenFrankenDriver_SFXMutex`, логирует ошибки в `%ProgramData%\OpenFrankenDriver\setup.log`.
- **Чистый Win32 UI + CLI:** Отрисовывается через нативный Win32 GDI/GDI+ с поддержкой DPI-масштабирования и автоопределением языка RU/EN (`--lang=ru|en`); при передаче `--silent` / `-s` / `/silent` выполняет тихую распаковку и пробрасывает аргументы в `setup.exe`.

---

## 5. Нативный установщик и деинсталлятор (`src/setup_rust`)

[`src/setup_rust`](../src/setup_rust) выполняет полный цикл установки и удаления напрямую через Win32 API, `SetupAPI` и `pnputil.exe`:

| Модуль | Ответственность |
| --- | --- |
| [`main.rs`](../src/setup_rust/src/main.rs) | Точка входа, `Local\OpenFrankenDriver_SetupMutex`, локализация (`--lang=ru|en`), разбор CLI-ключей (`--silent`, `--clean`, `--nvpi`, `--no-wu-block`, `--uninstall`) |
| [`i18n.rs`](../src/setup_rust/src/i18n.rs) | Автоопределение языка интерфейса (`GetUserDefaultUILanguage`, `0x19` = RU) и перевод строк RU/EN |
| [`installer.rs`](../src/setup_rust/src/installer.rs) | 10-шаговый атомарный пайплайн установки: stage -> пост-stage очистка (Upgrade / Clean Install) -> `/install` с откатом OEM INF при сбое и симметричным управлением WU |
| [`uninstaller.rs`](../src/setup_rust/src/uninstaller.rs) | Полное удаление Display/Audio/PPC/Virtual Audio (`nvvad.cat`), Win32 NVCPL, PhysX, кэшей и откат политики Windows Update |
| [`gpu.rs`](../src/setup_rust/src/gpu.rs) | Отделение PCI Display GPU (`is_display_gpu`) от Audio/USB-C, строгий поиск HWID без комментариев, проверка `CatalogFile = nv_disp.cat`, структурная фильтрация `oem*.inf` и разбор `oem<digits>.inf` из вывода `pnputil` |
| [`physx_manifest.rs`](../src/setup_rust/src/physx_manifest.rs) | Декларативная установка и удаление PhysX-библиотек и веток реестра `x86`/`x64` из `physx_manifest.json` |
| [`win32.rs`](../src/setup_rust/src/win32.rs) | Работа с реестром (`RegView::Native64`/`Wow32`), SetupAPI (проверка статуса devnode Display GPU, чистка фантомных/зависших устройств, MSI-прерывания), ограниченные по времени команды с **Win32 Job Object** (`TerminateJobObject`), службы и логирование в `%ProgramData%\OpenFrankenDriver\setup.log` |
| [`shortcut.rs`](../src/setup_rust/src/shortcut.rs) | Создание и очистка `.lnk`-ярлыков через COM `IShellLinkW` |
| [`slides.rs`](../src/setup_rust/src/slides.rs) | Загрузка, EN/RU локализация (`title_en`/`quote_en`) и перемешивание витрины 17 игр из `Showcase\showcase.json` |
| [`ui.rs`](../src/setup_rust/src/ui.rs) | Окно мастера установки (Win32 GDI+, кастомные контролы, двуязычные пиксельные анимации стадий `ЭТАП`/`STAGE`, живой лог и витрина игр) |

### Порядок шагов установки (`installer::run_install`)

1. Проверка безопасного режима Windows (блокировка при Safe Mode) и неразрушающая остановка активных процессов/служб (`stop_processes_and_services_pre_stage`), очистка временных шейдерных/GL-кэшей (старые компоненты `PhysX`, `NVCPL`, реестр и `oem*.inf` в `DriverStore` до проверки нового пакета не удаляются).
2. Установка `FrankenDriver\FrankenDriver.cer` в системные хранилища сертификатов (`Root`, `CA`, `TrustedPublisher`; ошибка `Root` или `TrustedPublisher` останавливает установку).
3. Предварительная настройка политик до запуска PnP: `DisableLoad=1` для плагинов контейнера (`_nvtopps`, `_DisplayDriverRAS`, `NvProfileUpdaterPlugin`), установка или симметричное снятие (`restore_wu_driver_policy`) блокировки обновлений драйвера Windows Update (`ExcludeWUDriversInQualityUpdate=1`, `SearchOrderConfig=0`) и флаги `NVTweak`.
4. Удаление конфликтующих Store AppX-пакетов `NVIDIAControlPanel` (с 12-секундным таймаутом и Job Object).
5. Проверка/staging видеодрайвера в `DriverStore` (`pnputil /add-driver <inf>`, лимит 120 с) с сохранением `oem<digits>.inf` при переустановке той же версии; только после успешного stage — удаление старых `oem*.inf` (`Clean Install` удаляет Display/Audio/PPC/`nvvad`; обычное обновление — только старые Display OEM INF), в `Clean Install` — очистка `PhysX`/`NVCPL`/реестра NVIDIA/ARP и фантомных устройств, затем установка `pnputil /add-driver <inf> /install` (лимит 600 с, при сбое — автоматический откат добавленного OEM INF).
6. Обновление `NGXCore` (`nvngx_update.exe -forced_update`, таймаут 4 с), проверка режима прерываний MSI, удаление зависших корневых устройств (`ROOT\NVMODULETRACKER`, `ROOT\NVVHCI`) и подтверждение статуса Display GPU в Диспетчере устройств (с откатом OEM INF при Code 43 / Code 52 и отдельной диагностикой UEFI Secure Boot).
7. Установка USB-C контроллера `PPC\nvppc.inf` (только при наличии PCI ID VirtualLink RTX 20xx) и аудиодрайвера `HDAudio\nvhda.inf` (таймаут 60 с).
8. Декларативное развёртывание `PhysX` через `physx_manifest.json` и опциональная установка **NVIDIA Profile Inspector v3.0.2.1**.
9. Тихая установка недостающих **VC++ Redistributable 2015–2022 (`x64`/`x86`)** (таймаут 180 с на пакет), копирование `%ProgramFiles%\OpenFrankenDriver\uninstaller.exe` и регистрация в «Установленных приложениях» Windows (`BlockWuApplied`).
10. Деплой автономной Win32 Панели управления NVIDIA (`nvcplui.exe`, `nvcpluir.dll`, `nvImage.dll`, `NvGpuUtilization.exe`, `EULA.txt`) строго в финале установки, регистрация контекстного меню рабочего стола, ярлыков и запуск `NVDisplay.ContainerLocalSystem`.

---

## 6. Автономная Win32 Панель управления (`Display.NVCPL`)

Современные DCH-драйверы по умолчанию не содержат классической Win32-панели управления и устанавливают её только через Microsoft Store. На урезанных сборках Windows / LTSC без Store панель управления отсутствует полностью.

Сборка извлекает Win32-бинари из `Display.Driver\NVCPL\*.appx`, а `setup.exe` разворачивает их напрямую в `C:\Program Files\NVIDIA Corporation\Control Panel Client\`, прописывает `App Paths`, пункт контекстного меню рабочего стола и ярлыки на рабочем столе и в меню «Пуск».
