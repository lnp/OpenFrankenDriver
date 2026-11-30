# Архитектура OpenFrankenDriver v2

OpenFrankenDriver v2 — полностью нативный пакет установки модифицированных драйверов NVIDIA для видеокарт-мутантов (laptop-on-desktop сборок). Вся цепочка доставки и установки построена на собственном открытом коде на **Rust + Win32 SetupAPI**, без `NVI2.DLL`, 32-битного COM-инсталлятора NVIDIA и компонента `NVIDIA App`.

---

## 1. Обзор пайплайна

```text
  Официальный WHQL-драйвер NVIDIA (.exe)
                 |
                 v
     [1] scripts/inject.py (INF)
         - Автодетекция кодировки (UTF-16LE / UTF-8 BOM / latin1) и удаление CopyINF (nvpcf.inf, nvppc.inf)
         - Динамический поиск `ntamd64`-таблиц через `[Manufacturer]` (с fallback `NVIDIA_Devices.NTamd64*`) и строгий маппинг доноров по `templates` (`data/devices.json`, `fallback_sections` требуют явного `--allow-fallback-sections`)
         - Валидация консистентности devices.json и коллизий со стоковым nv_dispi.inf, вставка внутрь [Strings]
         - Внедрение 70 конфигураций из data/devices.json
         - Инъекция HKR,,RM1457588,%REG_DWORD%,1 (обход Error 43)
                 |
                 v
     [2] scripts/audit_guards.py + diff_driver.py + nvcpl_pkg.py + prune.py + physx_pkg.py + pack_showcase_v12.py + signing.py + rust_build.py + smoke_check.py + build.py + release.py + vhd_verify.py
         - NVI Phase Guard (все .nvi в оставляемых каталогах) + Container Plugin Guard + structural diff (`--audit-only --baseline`)
         - Генерация декларативного PhysX/physx_manifest.json
         - Распаковка Win32 NVCPL из NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle и проверка PE-импортов + DELAY_IMPORT + локалей (`root > en-US`)
         - Вырезание NVI2, NvApp, ShadowPlay, Telemetry, FrameViewSDK + чистка Display.Driver (вкл. `.p_`/`.pb_`/`.??_` и WSL2 .so) и CopyINF во всех Display.Driver/*.inf
         - Сборка и подпись nv_disp.cat (CatalogVersion=2, SHA256, RFC3161 или --offline без TSA, try/finally)
         - Кеш движка Rust по SHA-256 (`build_cache/engine/<hash>/`, `--prebuilt-engine`, `--rebuild-engine`)
         - Pre-pack Smoke Check (SourceDisksFiles, CopyFiles, CopyINF, висячие AddReg/Services/RegisterDlls, CatalogFile*, WDK `infverif.exe` у всех INF, HDAudio, PPC и PE-импорты NVCPL) + headless проверка (`vhd_verify.py`)
                 |
                 v
     [3] Компиляция Rust-воркспейса (`src/Cargo.toml`, static CRT)
         - crates/ofd_core (`ofd_core`) -> общие константы, EN/RU i18n, Win32/GDI-примитивы, логирование, retry и поиск rc.exe
         - setup.exe (`open_franken_setup` / src/setup_rust) -> подпись Authenticode
         - sfx_stub.exe (`open_franken_sfx` / src/sfx_rust) + ;!@OFD@!1 + payload.7z -> подпись Authenticode
```

---

## 2. База устройств и динамический резолвер (`scripts/inject.py`)

NVIDIA меняет внутренние номера секций (`Section005`, `Section011` и т.д.) между версиями драйверов и ветками ОС.

1. В [`data/devices.json`](../data/devices.json) хранится схема `schema_version: 2`: секция `templates` (эталонные донорские ID `donor`, резервные `fallbacks` и `fallback_sections`) и 70 целевых конфигураций мутантов (`devices`).
2. Скрипт находит таблицы через `[Manufacturer]` (выбирая `ntamd64`-модели, с резервным поиском `[NVIDIA_Devices.NTamd64*]`) в оригинальном `nv_dispi.inf` и сопоставляет доноров из `templates` (`donor` -> `fallbacks` -> базовый `VEN+DEV`; переход к статическим `fallback_sections` по умолчанию запрещён и требует явного `--allow-fallback-sections`), исключая дубликаты со стоком.
3. Автоматически перенаправляет записи мутантов на актуальные `SectionXXX` конкретного выпуска, вставляет строки строго внутрь `[Strings]` и добавляет `HKR,,RM1457588,%REG_DWORD%,1` только в задействованные `nv_miscBase_addreg__XX`.
4. Удаляет висячие ссылки `CopyINF` (`nvpcf.inf`, `nvppc.inf`) и сохраняет исходную кодировку INF (UTF-16LE, UTF-8 BOM или `latin1`).

---

## 3. Сертификат и сохранность ядра WHQL (`nvlddmkm.sys`)

- **Подпись драйвера:** При модификации `nv_dispi.inf` штатная подпись `nv_disp.cat` перестаёт совпадать с INF. Скрипт сборки предварительно разворачивает сжатые библиотеки (`.dl_` / `.ex_` / `.sy_`), пересобирает каталог через `makecat.exe` и подписывает `nv_disp.cat` (а также `setup.exe` и финальный `.exe`) с меткой времени DigiCert RFC3161.
- **Нетронутый бинарник ядра:** `nvlddmkm.sys`, а также пользовательские компоненты DirectX, Vulkan, CUDA и OpenCL не изменяются и сохраняют встроенную подпись Microsoft/NVIDIA WHQL. Тестовый режим Windows (`testsigning`) не используется, античиты (Easy Anti-Cheat, BattlEye, Riot Vanguard, VAC, FaceIT) работают без ограничений.
- **Хранилище сертификатов:** На этапе установки `setup.exe` импортирует `FrankenDriver\FrankenDriver.cer` через `certutil -addstore -f` в `Root`, `CA` и `TrustedPublisher`, благодаря чему PnP устанавливает модифицированный INF без блокировок Windows и без красных окон безопасности.

---

## 4. Нативный SFX-распаковщик (`src/sfx_rust`)

[`src/sfx_rust`](../src/sfx_rust) полностью заменяет проприетарный `7zSD`-распаковщик NVIDIA (`PackageLauncher.exe`):

- **Многопоточная распаковка с retry:** Использует крейт `sevenz-turbo` для параллельного декодирования блоков `LZMA2` (~809 МиБ распаковываются за ~5–9 секунд против 30+ секунд у однопоточного стаба), повторяет операции при кратковременных блокировках Defender/AV и сбрасывает `HIDDEN|SYSTEM|READONLY`.
- **Метаданные OFD и безопасность путей:** Читает блок `;!@OFD@!1 ... ;!@OFD_END@!` (версия драйвера и каталог распаковки `%SystemDrive%\NVIDIA\OpenFrankenDriver\<ver>`), проверяет целостность 7z-оверлея, в `safe_join` блокирует traversal, NTFS ADS (`:`) и DOS-имена (`CON`, `NUL`, `COM*`/`LPT*`), а маркер `.ofd_sfx_unpack` защищает пользовательские папки от случайного удаления.
- **Защита от параллельного запуска:** Перед распаковкой проверяет `Local\OpenFrankenDriver_SetupMutex` и удерживает `Local\OpenFrankenDriver_SFXMutex` вплоть до захвата мьютекса процессом `setup.exe`, логирует ошибки в `%ProgramData%\OpenFrankenDriver\setup.log`.
- **Чистый Win32 GDI UI + CLI:** Отрисовывается через чистый Win32 GDI (с `ExtTextOutW` `ETO_OPAQUE`) с поддержкой DPI-масштабирования и автоопределением языка RU/EN (`--lang=ru|en`); при передаче `--silent` / `-s` / `/s` / `/silent` / `/q` выполняет тихую распаковку, пробрасывает аргументы в `setup.exe` и синхронно удаляет временную папку после выхода `setup.exe`.

---

## 5. Нативный установщик и деинсталлятор (`src/setup_rust`)

[`src/Cargo.toml`](../src/Cargo.toml) объединяет общую библиотеку [`src/crates/ofd_core`](../src/crates/ofd_core/src/lib.rs), распаковщик [`src/sfx_rust`](../src/sfx_rust/src/main.rs) и установщик [`src/setup_rust`](../src/setup_rust), который выполняет полный цикл установки и удаления напрямую через Win32 API, `SetupAPI` и `pnputil.exe`:

| Модуль | Ответственность |
| --- | --- |
| [`ofd_core`](../src/crates/ofd_core/src/lib.rs) | Общий крейт воркспейса: IPC/mutex-константы, единый CLI-парсер и вывод в родительскую консоль (`cli`), EN/RU локализация, Win32 FFI-структуры и `OwnedHandle`, GDI-примитивы (`get_dpi_for_window`), потокобезопасный `setup.log`, retry при блокировке AV и [`rc_finder.rs`](../src/crates/ofd_core/rc_finder.rs) |
| [`main.rs`](../src/setup_rust/src/main.rs) | Точка входа, `Local\OpenFrankenDriver_SetupMutex`, `panic::set_hook` в лог, разбор и валидация CLI-ключей (`--silent`/`/s`, `--clean`, `--nvpi`, `--no-nvpi`, `--no-wu-block`, `--no-physx`, `--no-hdaudio`, `--no-nvcpl`, `--no-vcpp`, `--dry-run`, `--validate-package`, `--verify-installed`, `--package-dir`, `--log-file`, `--report-json`, `--uninstall`, `--version`, `--help`, exit `2` на неизвестном флаге), возврат кода `3010` при ребуте |
| [`i18n.rs`](../src/setup_rust/src/i18n.rs) | Реэкспорт EN/RU локализации из `ofd_core::i18n` (`GetUserDefaultUILanguage`, `0x19` = RU) и `--lang` |
| [`sys_ops.rs`](../src/setup_rust/src/sys_ops.rs) | Трейт транзакционных системных операций `SystemOps`, реальная реализация `LiveWin32Ops` и виртуальный `VirtualOps` (`list_dir_paths`, `reg_enum_subkeys`) для dry-run и юнит-тестов |
| [`installer/`](../src/setup_rust/src/installer/mod.rs) | Модульный 10-шаговый транзакционный пайплайн с `InstallTxn`-откатом: `mod.rs` (оркестратор), `cleanup.rs` (кэши/OEM/ARP/WU-политика), `post_install.rs` (верификация, NGXCore, NVPI, VC++, ARP), `nvcpl.rs` (Store AppX + `Remove-AppxProvisionedPackage` + Win32 NVCPL), `tests.rs` |
| [`uninstaller.rs`](../src/setup_rust/src/uninstaller.rs) | Полное удаление Display/Audio/PPC/Virtual Audio (`nvvad.cat`) с отчётом об ошибках `pnputil`, Win32 NVCPL (и флагов `package_meta.json`), плагинов/NVI, PhysX, кэшей, восстановлением политики Windows Update и самоочисткой |
| [`gpu.rs`](../src/setup_rust/src/gpu.rs) | Отделение PCI Display GPU (`is_display_gpu`) от Audio/USB-C, проверка `ProviderName == NVIDIA`, скоринг специфичности `HWID`, защита OEM INF мутантов по `RM1457588=1` и декларативные контракты `PackageMeta` |
| [`physx_manifest.rs`](../src/setup_rust/src/physx_manifest.rs) | Декларативная установка и удаление PhysX-библиотек, реестра `x86`/`x64` и безопасное обновление `PATH` без риска перезаписи при сбое чтения |
| [`win32/`](../src/setup_rust/src/win32/mod.rs) | Модульные Win32-примитивы: `ffi.rs`, `registry.rs` (`RegView`, `reg_read_string_checked`), `process.rs` (`CREATE_SUSPENDED` + Job Object, службы, самоочистка), `devnode.rs` (SetupAPI/`CM_Get_DevNode_Status`, MSI, DriverStore), `mod.rs`, `tests.rs` |
| [`shortcut.rs`](../src/setup_rust/src/shortcut.rs) | Создание и адресная очистка известных `.lnk`-ярлыков NVCPL/NVPI через COM `IShellLinkW` с RAII COM-гардами и проверкой `HRESULT` |
| [`slides.rs`](../src/setup_rust/src/slides.rs) | Встроенный Cell-RLE декодер запечённого пака `data/showcase_v12.bin`, EN/RU локализация и перемешивание витрины 17 игр |
| [`ui/`](../src/setup_rust/src/ui/mod.rs) | Модульный Win32 GDI/GDI+ интерфейс (`mod.rs`, `win_ffi.rs`, `state.rs` с `DeskGeometry` и физикой свайпа/желе с `WM_MOUSEMOVE` + `UpdateWindow`, `gdi.rs`, `sidebar.rs`, `screens.rs`, `showcase_v12.rs` на быстром 32-bpp `DIBSection` + 2×4 пиксели + `BitBlt`, `mascot_physics.rs`, `mascot_render.rs`, `tests.rs`) |

### Порядок шагов установки (`installer::run_install`)

1. Проверка безопасного режима Windows (блокировка при Safe Mode) и неразрушающая остановка активных процессов/служб (`stop_processes_and_services_pre_stage`).
2. Импорт `FrankenDriver\FrankenDriver.cer` в хранилища (`Root`, `CA`, `TrustedPublisher`; ошибка `Root` или `TrustedPublisher` останавливает установку).
3. Предварительная настройка политик до запуска PnP: `DisableLoad=1` для плагинов контейнера (`_nvtopps`, `_DisplayDriverRAS`, `NvProfileUpdaterPlugin`), снимок и установка (или восстановление при `--no-wu-block`) политики Windows Update и флаги `NVTweak`.
4. Проверка/staging выбранного видеодрайвера в `DriverStore` (`pnputil /add-driver <inf>`, лимит 120 с) и резервный экспорт прежних Display OEM INF через `pnputil /export-driver` во временный каталог отката.
5. Только после успешного stage: очистка старых кэшей (`cleanup_legacy_and_caches`), удаление старых `oem*.inf` (`Clean Install`: Display/Audio/PPC/`nvvad`; Upgrade: только старые Display OEM), в `Clean Install` — чистка `PhysX`/каталогов/`ARP`/реестра NVIDIA, затем установка `pnputil /add-driver <inf> /install` (лимит 600 с).
6. **Верификация (`confirm_display_install`) и пост-настройка:** проверка файлов `System32` (при `pnputil /install != 3010`) и devnode Display GPU (обязательная проверка `Code 52` / `Code 43` в т.ч. при pending reboot; при сбое — удаление нового OEM INF и восстановление прежнего драйвера из backup); далее настройка `NGXCore` для выбранного INF, проверка MSI-прерываний и очистка `ROOT\NVMODULETRACKER` / `ROOT\NVVHCI`.
7. Установка USB-C контроллера `PPC\nvppc.inf` (при наличии VirtualLink RTX 20xx) и аудиодрайвера `HDAudio\nvhda.inf` (таймаут 60 с).
8. Декларативное развёртывание `PhysX` через `physx_manifest.json` и установка **NVIDIA Profile Inspector v3.0.2.1** (отмечен по умолчанию, отключается ключом `--no-nvpi`).
9. Тихая установка недостающих **VC++ Redistributable 2015–2022 (`x64`/`x86`)** (таймаут 180 с на пакет), копирование `%ProgramFiles%\OpenFrankenDriver\uninstaller.exe` и регистрация в «Установленных приложениях» Windows (`EstimatedSize`, `BlockWuApplied`, снимок WU).
10. Если выбрана классическая панель: удаление конфликтующего Store AppX `NVIDIAControlPanel` (включая `Remove-AppxProvisionedPackage -Online` и 0-байтные ключи `InstalledPfns`), краткая остановка `NVDisplay.ContainerLocalSystem` перед копированием 5 файлов в `Control Panel Client`, регистрация контекстного меню/ярлыков и запуск службы контейнера. После выхода `setup.exe` папка с маркером `.ofd_sfx_unpack` удаляется автоматически (или через `MoveFileExW` при перезагрузке).

---

## 6. Автономная Win32 Панель управления (`Display.NVCPL`)

Современные DCH-драйверы по умолчанию не содержат классической Win32-панели управления и устанавливают её только через Microsoft Store. На урезанных сборках Windows / LTSC без Store панель управления отсутствует полностью.

Сборка извлекает Win32-бинари из `Display.Driver\NVCPL\*.appx`, а `setup.exe` разворачивает их напрямую в `C:\Program Files\NVIDIA Corporation\Control Panel Client\`, прописывает `App Paths`, пункт контекстного меню рабочего стола и ярлыки на рабочем столе и в меню «Пуск».
