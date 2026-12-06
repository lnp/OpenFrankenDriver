# Архитектура OpenFrankenDriver v2

OpenFrankenDriver v2 — полностью нативный пакет установки модифицированных драйверов NVIDIA для видеокарт-мутантов (laptop-on-desktop сборок). Вся цепочка доставки и установки построена на собственном открытом коде на **Rust + Win32 SetupAPI**, без `NVI2.DLL`, 32-битного COM-инсталлятора NVIDIA и компонента `NVIDIA App`.

---

## 1. Обзор пайплайна

```text
  Официальный WHQL-драйвер NVIDIA (.exe)
                 |
                 v
     [1] scripts/inject.py (INF)
         - Автодетекция кодировки (UTF-16LE / UTF-8 BOM / latin1) и приведение RM1457588=1 в нужных секциях
         - Динамический поиск `ntamd64`-таблиц через `[Manufacturer]` (с fallback `NVIDIA_Devices.NTamd64*`) и строгий маппинг доноров по `templates` (`data/devices.json`)
         - Валидация консистентности devices.json и коллизий со стоковым nv_dispi.inf, вставка внутрь [Strings]
         - Внедрение 70 конфигураций из data/devices.json
         - Инъекция HKR,,RM1457588,%REG_DWORD%,1 (обход Error 43)
                 |
                 v
     [2] scripts/inf_utils.py + audit_guards.py + nvcpl_pkg.py + prune.py + physx_pkg.py + signing.py + ofb_pack.py + rust_build.py + smoke_check.py + build.py + release.py + vhd_verify.py (dev-генератор витрины: tools/pack_showcase_v12.py)
         - Однопроходная распаковка официального архива через `7z x`, поддержка --unpacked-dir в build.py/release.py и предупреждения partial_build_skips при неполных таблицах новых OS-билдов
         - Радар 625.xx+: аудит .nvi-фаз активных/транслируемых компонентов (PhysX, MSVCRT, HDAudio, PPC + unlisted .nvi; мёртвый DisplayDriver.nvi пропускается), предупреждение о неизвестных плагинах Display.NvContainer/plugins и новых вырезаемых корневых папках
         - Генерация декларативного PhysX/physx_manifest.json и экспорт контрактов cleanup.* / inf_markers_* в Showcase/package_meta.json
         - Распаковка Win32 NVCPL (nvcpl_pkg.inspect_nvcpl_package) с авто-добором транзитивных DLL, проверкой PE-импортов + DELAY_IMPORT + локалей (`root > en-US`)
         - Вырезание NVI2, NvApp, ShadowPlay, Telemetry, FrameViewSDK + чистка Display.Driver (вкл. `.p_`/`.pb_`/`.??_`, SDF-декомпрессия в inf_utils.py и WSL2 .so) и CopyINF во всех Display.Driver/*.inf (корень оставляет только подписанный uninstaller.exe)
         - Ранний INF-гейт (`smoke_check.validate_package_infs`) сразу после prune.py до сборки nv_disp.cat (CatalogVersion=2, SHA256, RFC3161 или --offline без TSA) и компиляции Rust
         - Content-hash кеш Rust (`open_franken_setup`, штамп пройденных `cargo test` для пропуска избыточных прогонов без `--force-rust-tests`)
         - Финальный Smoke Check (`uninstaller.exe`, подписи, `HDAudio`/`PPC`, `infverif.exe`), генерация `.release.json` + `.release_notes.md`, а также 2-командный live VHD-цикл (`vhd_verify.py prepare / collect --target all` с авто-продолжением после `3010` через `phase2.flag` + `RunOnce` и вердиктом PASS/FAIL)
                 |
                 v
     [3] Компиляция Rust-воркспейса (`src/Cargo.toml`, static CRT)
         - crates/ofd_core (`ofd_core`) -> общие константы, EN/RU i18n, CLI/текст, BackBuffer, Win32/GDI-примитивы, логирование, retry и поиск rc.exe
         - uninstaller.exe (`open_franken_setup`, подписанная копия внутри Group 0)
         - setup.exe (`open_franken_setup` / src/setup_rust) + ;!@OFD@!1 + OFB1 payload (Brotli q=7) -> финальная подпись Authenticode
```

---

## 2. База устройств и динамический резолвер (`scripts/inject.py`)

NVIDIA меняет внутренние номера секций (`Section005`, `Section011` и т.д.) между версиями драйверов и ветками ОС.

1. В [`data/devices.json`](../data/devices.json) хранится схема `schema_version: 2`: секция `templates` (эталонные донорские ID `donor` и резервные `fallbacks`) и 70 целевых конфигураций мутантов (`devices`).
2. Скрипт находит таблицы через `[Manufacturer]` (выбирая `ntamd64`-модели, с резервным поиском `[NVIDIA_Devices.NTamd64*]`) в оригинальном `nv_dispi.inf` и сопоставляет доноров из `templates` (`donor` -> `fallbacks` -> базовый `VEN+DEV`), исключая дубликаты со стоком.
3. Автоматически перенаправляет записи мутантов на актуальные `SectionXXX` конкретного выпуска, вставляет строки строго внутрь `[Strings]` и добавляет `HKR,,RM1457588,%REG_DWORD%,1` только в задействованные `nv_miscBase_addreg__XX`.
4. Сохраняет исходную кодировку INF (`UTF-16LE`, `UTF-8 BOM` или `latin1`); удаление висячих ссылок `CopyINF` (`nvpcf.inf`, `nvppc.inf`) выполняет общий проход `scripts/prune.py`.

---

## 3. Сертификат и сохранность ядра WHQL (`nvlddmkm.sys`)

- **Подпись драйвера:** При модификации `nv_dispi.inf` штатная подпись `nv_disp.cat` перестаёт совпадать с INF. Скрипт сборки предварительно разворачивает сжатые библиотеки (`.dl_` / `.ex_` / `.sy_`), пересобирает каталог через `makecat.exe` и подписывает `nv_disp.cat` (а также `setup.exe` и финальный `.exe`) с меткой времени DigiCert/Sectigo/GlobalSign RFC3161 (либо без TSA при `--offline`).
- **Нетронутый бинарник ядра:** `nvlddmkm.sys`, а также пользовательские компоненты DirectX, Vulkan, CUDA и OpenCL не изменяются и сохраняют встроенную подпись Microsoft/NVIDIA WHQL. Тестовый режим Windows (`testsigning`) не используется, античиты (Easy Anti-Cheat, BattlEye, Riot Vanguard, VAC, FaceIT) работают без ограничений.
- **Хранилище сертификатов:** На этапе установки `setup.exe` (и деинсталлятор `uninstaller.exe`) нативно импортирует и удаляет `FrankenDriver\FrankenDriver.cer` напрямую через Win32 CryptoAPI (`crypt32.dll`: `CertOpenStore`, `CertAddCertificateContextToStore`, `CertDeleteCertificateFromStore` без запуска `certutil.exe`) в хранилищах `Root`, `CA` и `TrustedPublisher`, благодаря чему PnP устанавливает модифицированный INF без блокировок Windows и без красных окон безопасности.

---

## 4. Встроенный распаковщик `OFB1` (`src/setup_rust/src/ofb_archive.rs`)

Распаковка интегрирована прямо в [`setup.exe`](../src/setup_rust/src/ofb_archive.rs) (отдельный SFX-процесс/окно и внешний архиватор для целевого `.exe` не используются):

- **Мгновенный старт (`< 50 мс`) и фоновый pure-Rust Brotli:** При запуске синхронно (~15–50 мс) извлекается только `Group 0` (~1.5 МБ: `package_meta.json`, `.cer`, `physx_manifest.json` и подписанный `uninstaller.exe`), сразу открывается главное окно установщика, а остальные файлы (`Group 1 Core` → `Group 2 PhysX` → `Group 3 VCPP`) параллельно декодируются pure-Rust `brotli-decompressor 5.0.3` + `crc32fast 1.5` (`opt-level = 3`, до 16 потоков через `.clamp(2, 16)`) и пишутся **строго последовательно `0 -> EOF` без предварительного `set_len()`** (`SeqFileState` — чтобы не вызывать NTFS VDL `CcZeroData` zero-fill на VHD/SSD, с немедленным закрытием хэндла на `EOF`).
- **Приоритетные группы и барьеры:** Если пользователь сразу нажал «Установить», установщик начинает с `Group 0`/`Group 1` (`Display.Driver`, `NVCPL`, `HDAudio`, `NVPI`), пропуская невыбранный `PhysX` (`skip_physx`, `Group 2`) или уже актуальный `VC++` (`skip_vcpp`, `Group 3`). Под Крипером отображается анимированная стадия **«РАСПАКОВКА» / `UNPACKING`** с живым прогрессом в CRT.
- **Безопасность путей и самоочистка:** Читает блок `;!@OFD@!1 ... ;!@OFD_END@!` + `OFB1` TOC с проверкой `CRC32` и границ PE/Authenticode, в `safe_join` блокирует traversal, NTFS ADS (`:`), reparse points и DOS-имена (`CON`, `NUL`, `COM*`/`LPT*`), а маркер `.ofd_sfx_unpack` защищает пользовательские папки от случайного удаления.
- **Защита от параллельного запуска:** Удерживает `Local\OpenFrankenDriver_SetupMutex` и логирует в `%ProgramData%\OpenFrankenDriver\setup.log`.

---

## 5. Нативный установщик и деинсталлятор (`src/setup_rust`)

[`src/Cargo.toml`](../src/Cargo.toml) объединяет общую библиотеку [`src/crates/ofd_core`](../src/crates/ofd_core/src/lib.rs) и единый установщик [`src/setup_rust`](../src/setup_rust), который выполняет полный цикл распаковки, установки и удаления напрямую через Win32 API, `SetupAPI` и `pnputil.exe`:

| Модуль | Ответственность |
| --- | --- |
| [`ofd_core`](../src/crates/ofd_core/src/lib.rs) | Общий крейт воркспейса: IPC/ARP/mutex-константы (`ARP_KEY_PATH`, `APP_DIR_NAME`), единый CLI-парсер и вывод в родительскую консоль (`cli`), EN/RU локализация, INF/command-line текст (`strip_inf_comment`, `parse_exe_path_from_cmd`), Win32 FFI-структуры и `OwnedHandle`, общая FS-очистка (`fs_win`), общие GDI-примитивы (`BackBuffer`, `show_error_box`, `draw_close_x_glyph`, `get_dpi_for_window`), потокобезопасный `setup.log`, retry при блокировке AV и [`rc_finder.rs`](../src/crates/ofd_core/rc_finder.rs) |
| [`main.rs`](../src/setup_rust/src/main.rs) | Точка входа, `Local\OpenFrankenDriver_SetupMutex`, `panic::set_hook` в лог, реэкспорт `ofd_core::i18n`, разбор и валидация CLI-ключей (`--silent`/`/s`, `--clean`, `--nvpi`, `--no-nvpi`, `--allow-wu-drivers`/`--no-wu-block`, `--no-physx`, `--no-hdaudio`, `--no-nvcpl`, `--no-vcpp`, `--dry-run`, `--validate-package`, `--verify-installed`, `--package-dir`, `--log-file`, `--report-json`, `--uninstall`, `--lang=ru\|en`, `--version`, `--help`, exit `2` на неизвестном флаге), реализация `_with_ops` валидации/проверки с `VirtualOps`-тестами и код `3010` при ребуте |
| [`sys_ops.rs`](../src/setup_rust/src/sys_ops.rs) | Трейт транзакционных системных операций `SystemOps` (вкл. `read_bytes`, `is_service_running`), реальная реализация `LiveWin32Ops` и виртуальный `VirtualOps` (`list_dir_paths`, `reg_enum_subkeys`, `running_services`) для `--dry-run` и юнит-тестов |
| [`package_meta.rs`](../src/setup_rust/src/package_meta.rs) | Декларативные контракты `PackageMeta`, `ComponentSizesMb`, INF-маркеры и `_with_ops`-загрузчики `Showcase/package_meta.json` (с совместимым реэкспортом из `gpu.rs`) |
| [`installer/`](../src/setup_rust/src/installer/mod.rs) | Модульный 10-шаговый транзакционный пайплайн с `InstallTxn`-откатом: `mod.rs` (нативный `import_package_certs` через `crypt32.dll`, общий `install_optional_inf_group` для PPC/HDAudio, `dangling_root_devices`), `cleanup.rs` (data-driven `clean_processes`/`clean_services`/`ngx_model_subdirs`), `post_install.rs` (верификация, архитектурно-нейтральный DriverStore NGXCore с таймаутом `NGXUpdater` 1 с, NVPI, параллельный `VcppBgTask` x64/x86, ARP), `nvcpl.rs` (Store AppX + `Remove-AppxProvisionedPackage` + Win32 NVCPL), `tests.rs` |
| [`uninstaller.rs`](../src/setup_rust/src/uninstaller.rs) | Полное удаление Display/Audio/PPC/Virtual Audio (`nvvad.cat`) с отчётом об ошибках `pnputil` (по `PackageMeta::inf_markers_all`), Win32 NVCPL (и флагов `package_meta.json`), плагинов/NVI, PhysX, кэшей, нативным удалением сертификата через `crypt32.dll`, восстановлением политики Windows Update и самоочисткой |
| [`gpu.rs`](../src/setup_rust/src/gpu.rs) | Отделение PCI Display GPU (`is_display_gpu`) от Audio/USB-C, проверка `ProviderName == NVIDIA`, скоринг специфичности `HWID`, защита OEM INF мутантов по `RM1457588=1`, поиск OEM INF по data-driven `inf_markers_display`/`inf_markers_all` |
| [`physx_manifest.rs`](../src/setup_rust/src/physx_manifest.rs) | Декларативная установка и удаление PhysX-библиотек, реестра `x86`/`x64` и безопасное обновление `PATH` без риска перезаписи при сбое чтения |
| [`win32/`](../src/setup_rust/src/win32/mod.rs) | Модульные Win32-примитивы: `ffi.rs` (`crypt32.dll` CryptoAPI + Toolhelp/Wintrust), `registry.rs` (`RegView`, `reg_read_string_checked`), `process.rs` (`CREATE_SUSPENDED` + Job Object, односнимковый `terminate_processes_by_names`, службы с поллингом `50 ms`/`80 ms`, самоочистка), `devnode.rs` (SetupAPI/`CM_Get_DevNode_Status`, MSI, DriverStore), `mod.rs` (реэкспорт `ofd_core::gdi_shared::show_error_box`), `tests.rs` |
| [`shortcut.rs`](../src/setup_rust/src/shortcut.rs) | Создание и адресная очистка известных `.lnk`-ярлыков NVCPL/NVPI через COM `IShellLinkW` с RAII COM-гардами и проверкой `HRESULT` |
| [`slides.rs`](../src/setup_rust/src/slides.rs) | Встроенный Cell-RLE декодер запечённого пака `data/showcase_v12.bin`, EN/RU локализация и перемешивание встроенных V12-слайдов |
| [`ofb_archive.rs`](../src/setup_rust/src/ofb_archive.rs) | Парсер PE/OFB1 оверлея (`;!@OFD@!1` + бинарный TOC), проверка `--verify`, `safe_join`/reparse guard, многопоточный pure-Rust Brotli-распаковщик (`Group 0..3`, `SeqFileState` без `set_len()`, `UnpackShared`), `cleanup_partial_unpack_dir` |
| [`ui/`](../src/setup_rust/src/ui/mod.rs) | Модульный Win32 GDI/GDI+ интерфейс (`mod.rs` с рецентровкой по `WM_DISPLAYCHANGE` и поллингом фоновой распаковки + общий `BackBuffer`, `win_ffi.rs`, `state.rs` с `DeskGeometry` и физикой свайпа/желе, `gdi.rs` + глифы стадии `РАСПАКОВКА`/`UNPACKING`, `sidebar.rs` + прогресс распаковки в CRT и крипере, `screens.rs`, `showcase_v12.rs`, `mascot_physics.rs`, `mascot_render.rs`, `tests.rs`) |

### Порядок шагов установки (`installer::run_install`)

1. Предвалидация (`validate_clean_install_inputs` — при `--clean` до старта стадий проверяет `Display.NVCPL`), проверка безопасного режима Windows (блокировка при Safe Mode) и неразрушающая остановка активных процессов/служб (`stop_processes_and_services_pre_stage`).
2. Проверка совпадения `FrankenDriver\FrankenDriver.cer` с Authenticode-подписью `setup.exe`/каталога (`verify_package_cer_and_thumbprint`) и нативный импорт через `crypt32.dll` (`CertOpenStore` / `CertAddCertificateContextToStore`) в хранилища (`Root`, `CA`, `TrustedPublisher`; ошибка `Root` или `TrustedPublisher` останавливает установку).
3. Предварительная настройка политик до запуска PnP: только `DisableLoad=1` для плагинов контейнера (`_nvtopps`, `NvTopps`, `_DisplayDriverRAS`, `NvProfileUpdaterPlugin`) с сохранением `UndoOp` на откат.
4. Проверка/staging выбранного видеодрайвера в `DriverStore` (`pnputil /add-driver <inf>`, лимит 120 с) и резервный экспорт прежних Display OEM INF через `pnputil /export-driver` во временный каталог отката.
5. Удаление legacy `VulkanRT` (перед PnP), замена прежних Display OEM (`display_only=true`) и установка `pnputil /add-driver <inf> /install` (лимит 600 с).
6. **Верификация (`confirm_display_install`), отложенная очистка и USB-C PPC:** проверка devnode Display GPU (и файлов `System32` + активной привязки NVIDIA, если ребут не требуется; `Code 52` / `Code 43` с откатом к по-OEM изолированному бэкапу; `Code 14` = запрос ребута, `Code 22` отключённой второй GPU допускается); далее `cleanup_legacy_and_caches`, в `Clean Install` — чистка `PhysX`/каталогов/старых OEM/`ARP`/реестра драйвера NVIDIA (сохраняя `CUDA`/`Nsight`), `NVTweak`, `NGXCore` (с таймаутом `nvngx_update.exe` 1 с), MSI-прерывания, `ROOT\NVMODULETRACKER` / `ROOT\NVVHCI` и установка USB-C контроллера `PPC\nvppc.inf` (при наличии VirtualLink RTX 20xx).
7. Установка аудиодрайвера `HDAudio\nvhda.inf` (таймаут 60 с).
8. Декларативное развёртывание `PhysX` через `physx_manifest.json` и установка **NVIDIA Profile Inspector v3.0.2.1** (отмечен по умолчанию, отключается ключом `--no-nvpi`).
9. Фоновый overlap недостающих **VC++ Redistributable 2015–2022 (`x64`/`x86`)** (`vc_redist.x64` выполняется параллельно с NVPI и снимком/применением политики Windows Update, `vc_redist.x86` — параллельно с `Display.NVCPL` и ARP через `VcppBgTask`), установка классической **Win32 Панели управления (`Display.NVCPL`)** (с резервным копированием существующей при апгрейде, копированием в `Control Panel Client`, регистрацией `App Paths` / контекстного меню / ярлыков, удалением конфликтующего Store AppX `NVIDIAControlPanel` и запуском `NVDisplay.ContainerLocalSystem`).
10. Копирование `%ProgramFiles%\OpenFrankenDriver\uninstaller.exe` и регистрация в ARP (`EstimatedSize`, `BlockWuApplied`, `Install*`, `CertThumbprint`). После выхода `setup.exe` папка с маркером `.ofd_sfx_unpack` удаляется автоматически (через retry-очистку либо `MoveFileExW` при перезагрузке).

---

## 6. Автономная Win32 Панель управления (`Display.NVCPL`)

Современные DCH-драйверы по умолчанию не содержат классической Win32-панели управления и устанавливают её только через Microsoft Store. На урезанных сборках Windows / LTSC без Store панель управления отсутствует полностью.

Сборка извлекает Win32-бинари и транзитивные DLL из `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle`, а `setup.exe` разворачивает их напрямую в `C:\Program Files\NVIDIA Corporation\Control Panel Client\`, прописывает `App Paths`, пункт контекстного меню рабочего стола и ярлыки на рабочем столе и в меню «Пуск».

---

## 7. Автотесты и контроль качества

- **Rust (`cargo test --workspace`):** `ofd_core` (CLI, `OwnedHandle`, DPI, `retry_io`), `open_franken_setup` (`ofb_archive` PE/OFB1 оверлей, Brotli CRC32, path-traversal guard, приоритетные группы; детерминированные `VirtualOps`-тесты установки/откатов + барьеры распаковки + дымовой рендер UI и стадии `РАСПАКОВКА` в memory DC).
- **Python (`python -m unittest discover -s tests -v -b`):** доменные наборы [`test_inf_inject.py`](../tests/test_inf_inject.py), [`test_packaging.py`](../tests/test_packaging.py), [`test_build_release.py`](../tests/test_build_release.py), [`test_docs_sync.py`](../tests/test_docs_sync.py), [`test_ofb_pack.py`](../tests/test_ofb_pack.py) (общие фикстуры в [`pipeline_helpers.py`](../tests/pipeline_helpers.py)), включая реальный прогон `--unpacked-dir` через `build.run_build`.
- **Документация и стенд:** [`sync_release_docs.py`](../scripts/sync_release_docs.py) (`--check` сверяет SSOT, README, `SUPPORTED_DEVICES.md` и SVG), `release.py` валидирует готовый `.exe` через `OFB1` TOC (`ofb_pack.inspect_ofb`) и headless CLI (`--verify`, `--validate-package`, `--dry-run`), а [`vhd_verify.py`](../scripts/vhd_verify.py) обеспечивает полную живую проверку на чистых Windows 10/11 VHD с поддержкой `3010`-перезагрузки.
