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
         - Внедрение всех целевых конфигураций из `data/devices.json`
         - Инъекция HKR,,RM1457588,%REG_DWORD%,1 (обход Error 43)
                 |
                 v
     [2] scripts/inf_utils.py + audit_guards.py + nvcpl_pkg.py + prune.py + physx_pkg.py + signing.py + ofb_pack.py + rust_build.py + smoke_check.py + build.py + release.py + vhd_verify.py (dev-генератор витрины: tools/pack_showcase_v12.py)
         - Селективная распаковка официального архива через `7z x -i!` (без bloat-папок и WSL2 `.so*`), `--unpacked-dir` в build.py/release.py и жёсткий фейл `partial_build_skips` при неполных таблицах новых OS-билдов (обход `--allow-partial-os-skip`)
         - Радар 625.xx+ прямо в сборке: проверка новых верхнеуровневых папок (`--ignore-top-guard`), неизвестных плагинов `Display.NvContainer/plugins` (`--ignore-plugin-guard`) и исполняемого `PhysX.nvi` (`--ignore-phase-guard`), предупреждения о лишних `.nvi`, опциональные legacy-шаблоны (`"optional": true` в `data/devices.json`), аудит донорских режимов и доп. `nv_disp*.inf`
         - Compile-time SSOT: `data/build_profile.json` вшивается прямо в Rust (`include_str!` + `OnceLock`), генерируется `PhysX/physx_manifest.json` (если PhysX есть) и `Showcase/package_meta.json`
         - Извлечение Win32 NVCPL (`nvcpl_pkg.py`) с транзитивными DLL, проверкой PE/Delay импортов (детерминированный Win32-список + `%SystemRoot%\System32` без `nv*`/`cuda*`) и приоритетом локалей (`root > en-US`)
         - Вырезание NVI2/NvApp/ShadowPlay/Telemetry/FrameViewSDK, чистка `Display.Driver` (вкл. `_NvGSTPlugin.dll`, `.p_`/`.pb_`/`.??_`, WSL2 `.so`), удаление висячих `CopyINF`, `[SignatureAttributes]` и `AddSoftware` во всех `Display.Driver/*.inf`; ранняя обрезка корня до `uninstaller.exe`
         - Ранний INF-гейт (`smoke_check.validate_package_infs`) до сборки `nv_disp.cat` (`CatalogVersion=2`, SHA256, RFC3161 или `--offline`, кеш сертификата `build_cache/certs/*.verified.json`) и компиляции Rust
         - Content-hash кеш Rust (вкл. `data/build_profile.json`, `.tested_<hash>.stamp` без `--force-rust-tests`, кеш `uninstaller_<cert>_<mode>.exe`) + общий CLI (`--brotli-quality 0..11`)
         - Финальный Smoke Check (`signtool verify /v /pa` + offline leaf SHA1, `uninstaller.exe`, `HDAudio`/`PPC`, `infverif.exe`), проброс `--package-dir` из `build.py` в headless smoke, `.release.json` + `.release_notes.md`, а также live VHD-прогон (`vhd_verify.py prepare / collect --target all`, `--upgrade`, авто-ребут `3010`)
                 |
                 v
     [3] Компиляция Rust-воркспейса (`src/Cargo.toml`, static CRT)
         - crates/ofd_core (`ofd_core`) -> общие константы, EN/RU i18n, CLI/текст, BackBuffer, Win32/GDI-примитивы, логирование, retry и поиск rc.exe
         - uninstaller.exe (`open_franken_setup`, подписанная копия внутри Group 1 Core)
         - setup.exe (`open_franken_setup` / src/setup_rust) -> однопроходная запись `stub + ;!@OFD@!1 + OFB1` через `ofb_pack.py --prefix-file` (Brotli `q=7`, чанки `32 MiB`, `lgwin=24`) -> финальная подпись Authenticode
```

---

## 2. База устройств и динамический резолвер (`scripts/inject.py`)

NVIDIA меняет внутренние номера секций (`Section005`, `Section011` и т.д.) между версиями драйверов и ветками ОС.

1. В [`data/devices.json`](../data/devices.json) хранится схема `schema_version: 2`: секция `templates` (эталонные донорские ID `donor` и резервные `fallbacks`, вкл. `"optional": true` для старых чипов) и актуальный каталог конфигураций мутантов (`devices`).
2. Скрипт находит таблицы через `[Manufacturer]` (выбирая `ntamd64`-модели, с резервным поиском `[NVIDIA_Devices.NTamd64*]`) в оригинальном `nv_dispi.inf` и сопоставляет доноров из `templates` (`donor` -> `fallbacks` -> базовый `VEN+DEV`), исключая дубликаты со стоком.
3. Автоматически перенаправляет записи мутантов на актуальные `SectionXXX` конкретного выпуска, вставляет строки строго внутрь `[Strings]` и добавляет `HKR,,RM1457588,%REG_DWORD%,1` только в задействованные `nv_miscBase_addreg*` (или AddReg-секции с маркером `RM1457588`).
4. Сохраняет исходную кодировку INF (`UTF-16LE`, `UTF-8 BOM` или `latin1`); удаление висячих ссылок `CopyINF` (`nvpcf.inf`, `nvppc.inf`) выполняет общий проход `scripts/prune.py`.

---

## 3. Сертификат и сохранность ядра WHQL (`nvlddmkm.sys`)

- **Подпись драйвера:** При модификации `nv_dispi.inf` штатная подпись `nv_disp.cat` перестаёт совпадать с INF. Скрипт сборки предварительно разворачивает сжатые библиотеки (`.dl_` / `.ex_` / `.sy_`), пересобирает каталог через `makecat.exe` и подписывает `nv_disp.cat` (а также `setup.exe` и финальный `.exe`) с меткой времени DigiCert/Sectigo/GlobalSign RFC3161 (либо без TSA при `--offline`).
- **Нетронутый бинарник ядра:** `nvlddmkm.sys`, а также пользовательские компоненты DirectX, Vulkan, CUDA и OpenCL не изменяются и сохраняют встроенную подпись Microsoft/NVIDIA WHQL. Тестовый режим Windows (`testsigning`) не используется.
- **Совместимость с античитами и опциональный режим EAC:** большинство игр с античитами работает штатно по умолчанию. Для игр со строгими проверками каталога подписи (`Untrusted system file` на `nvldumdx.dll` или «DX11/DX12 не поддерживается», часто при Secure Boot) предусмотрен опциональный режим `--eac-compat`: сборка сохраняет оригинальный Microsoft WHQL-каталог в `FrankenDriver/nv_disp_whql_orig.cat` и формирует дополнительный не-PE каталог `FrankenDriver/nv_disp_eac.cat` (без хешей `.dll`/`.sys`/`.exe`). Установщик регистрирует WHQL-каталог в `CatRoot` как `ofd_whql_<digits>.cat` через `CryptCATAdminAddCatalog` (`wintrust.dll`), временно подменяет `NV_DISP.CAT` на `nv_disp_eac.cat` под охраной `EacCatalogSwapGuard`, при наличии старого Display OEM выполняет поэтапную замену (`stage` с таймаутом `600s`), записывает `EacWhqlCatalogName` в ARP и удаляет WHQL-каталог при откате, деинсталляции или повторной установке в обычном режиме. При включённом режиме Windows показывает 1 красное окно безопасности («Всё равно установить»).
- **Хранилище сертификатов и харденинг процесса:** На этапе установки `setup.exe` (и деинсталлятор `uninstaller.exe`) нативно импортирует и удаляет `FrankenDriver\FrankenDriver.cer` напрямую через Win32 CryptoAPI (`crypt32.dll`: `CertOpenStore`, `CertAddCertificateContextToStore`, `CertDeleteCertificateFromStore` без запуска `certutil.exe`) в хранилищах `Root`, `CA` и `TrustedPublisher` с проверкой `expected_thumbprint` от TOCTOU-подмены. Бинарник собирается с `/DEPENDENTLOADFLAG:0x800` ([`build.rs`](../src/setup_rust/build.rs)) и вызывает `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` на старте (защита от DLL hijacking при запуске из `Downloads`), а `--remap-path-prefix` + `/PDBALTPATH:%_PDB%` ([`rust_build.py`](../scripts/rust_build.py)) исключают локальные пути сборщика.

---

## 4. Встроенный распаковщик `OFB1` (`src/setup_rust/src/ofb_archive.rs`)

Распаковка интегрирована прямо в [`setup.exe`](../src/setup_rust/src/ofb_archive.rs) (отдельный SFX-процесс/окно и внешний архиватор для целевого `.exe` не используются):

- **Мгновенный старт (`< 50 мс`) и фоновый pure-Rust Brotli:** При запуске синхронно (~15–50 мс) извлекается только `Group 0` (<10 КБ: `Showcase/package_meta.json`), сразу открывается главное окно установщика, а остальные файлы (`Group 1 Core`: `Display.Driver`, `.cer`, `NVCPL`, `HDAudio`, `NVPI`, `uninstaller.exe` → `Group 2 PhysX` + `physx_manifest.json` → `Group 3 VCPP`) параллельно декодируются pure-Rust `brotli-decompressor 5.0.3` + `crc32fast 1.5` (`opt-level = 3`, до 16 потоков через `.clamp(2, 16)`) и пишутся **строго последовательно `0 -> EOF` без предварительного `set_len()`** (`SeqFileState` — чтобы не вызывать NTFS VDL `CcZeroData` zero-fill на VHD/SSD, с немедленным закрытием хэндла на `EOF`).
- **Приоритетные группы, ошибки и барьеры:** Если пользователь сразу нажал «Установить», установщик начинает с `Group 0`/`Group 1`, пропуская невыбранный `PhysX` (`skip_physx`, `Group 2`) или актуальный `VC++` (`skip_vcpp`, `Group 3`); ошибки декодирования изолированы по группам, пропуск групп учитывается до проверки места на диске, а прерванная распаковка чистит временную папку. Под Крипером отображается анимированная стадия **«РАСПАКОВКА» / `UNPACKING`** с живым прогрессом в CRT.
- **Безопасность путей и самоочистка:** Перед парсингом `OFB1` обрабатывается `--help`, далее читается блок `;!@OFD@!1 ... ;!@OFD_END@!` + `OFB1` TOC с проверкой `CRC32` и границ PE/Authenticode, в `safe_join` блокирует traversal, NTFS ADS (`:`), reparse points и DOS-имена (`CON`, `NUL`, `COM*`/`LPT*`), а маркер `.ofd_sfx_unpack` защищает пользовательские папки от случайного удаления.
- **Защита от параллельного запуска:** Удерживает `Local\OpenFrankenDriver_SetupMutex` и логирует в `%ProgramData%\OpenFrankenDriver\setup.log`.

---

## 5. Нативный установщик и деинсталлятор (`src/setup_rust`)

[`src/Cargo.toml`](../src/Cargo.toml) объединяет общую библиотеку [`src/crates/ofd_core`](../src/crates/ofd_core/src/lib.rs) и единый установщик [`src/setup_rust`](../src/setup_rust), который выполняет полный цикл распаковки, установки и удаления напрямую через Win32 API, `SetupAPI` и `pnputil.exe`:

| Модуль | Ответственность |
| --- | --- |
| [`ofd_core`](../src/crates/ofd_core/src/lib.rs) | Общий крейт воркспейса: IPC/ARP/mutex-константы (`ARP_KEY_PATH`, `APP_DIR_NAME`), единый CLI-парсер (`/allow-wu-drivers` и др.) и вывод в родительскую консоль (`cli`), EN/RU локализация, INF/command-line текст (`strip_inf_comment`, `parse_exe_path_from_cmd`), Win32 FFI-структуры, `OwnedHandle` и `reboot_system_now_detailed()` (`InitiateSystemShutdownExW` + fallback `ExitWindowsEx`), общая FS-очистка (`fs_win`), общие GDI-примитивы (`BackBuffer`, `show_error_box`, `draw_close_x_glyph`, `get_dpi_for_window`), потокобезопасный `setup.log`, retry при блокировке AV и [`rc_finder.rs`](../src/crates/ofd_core/rc_finder.rs) |
| [`main.rs`](../src/setup_rust/src/main.rs) | Точка входа, `SetDefaultDllDirectories(0x800)`, `Local\OpenFrankenDriver_SetupMutex`, `panic::set_hook` в лог, реэкспорт `ofd_core::i18n`, разбор и валидация CLI-ключей (`--silent`/`/s`, `--clean`, `--nvpi`, `--no-nvpi`, `--allow-wu-drivers`/`/allow-wu-drivers`/`--no-wu-block`, `--eac-compat`/`/eac-compat`, `--no-physx`, `--no-hdaudio`, `--no-nvcpl`, `--no-vcpp`, `--dry-run`, `--validate-package`, `--verify-installed`, `--package-dir`, `--log-file`, `--report-json`, `--uninstall`, `--lang=ru\|en`, `--version`, `--help`, exit `2` на неизвестном флаге/конфликте), запись `--report-json` даже при раннем сбое `OFB1` и код `3010` при ребуте |
| [`sys_ops.rs`](../src/setup_rust/src/sys_ops.rs) | Трейт транзакционных системных операций `SystemOps` (вкл. `read_bytes`, `is_service_running`, `register_whql_catalog`, `remove_whql_catalog`), реальная реализация `LiveWin32Ops` и виртуальный `VirtualOps` (`list_dir_paths`, `reg_enum_subkeys`, `running_services`) для `--dry-run` и юнит-тестов |
| [`package_meta.rs`](../src/setup_rust/src/package_meta.rs) | Compile-time SSOT-профиль из [`data/build_profile.json`](../data/build_profile.json) (`include_str!` + `OnceLock`), контракты `PackageMeta` / `ComponentSizesMb` (вкл. `eac_whql_catalog_file`, `eac_display_catalog_file`), INF-маркеры и загрузчики `Showcase/package_meta.json` |
| [`installer/`](../src/setup_rust/src/installer/mod.rs) | Модульный 10-шаговый транзакционный пайплайн с `InstallTxn`-откатом (вкл. `EacCatalogSwapGuard`, `UndoOp::RemoveWhqlCatalog`, `UndoOp::RestoreRegString`, рестарт `NVDisplay.ContainerLocalSystem` при откате и защиту предсуществовавшего PhysX/ARP на апгрейде): `mod.rs` (`crypt32.dll` импорт сертификатов, `wintrust.dll` EAC WHQL-каталог, `HDAudio`/`PPC`, защита сохранённого Display при `--clean`, откат NVCPL/Store), `cleanup.rs` (data-driven очистка с `full_uninstall: bool`, не сносящая `[AddReg]` нового драйвера при `--clean`), `post_install.rs` (верификация multi-GPU, DriverStore NGXCore с таймаутом `NGXUpdater` 1 с, NVPI, фоновый `VcppBgTask` x64/x86, ARP + `EacWhqlCatalogName`), `nvcpl.rs` (Store AppX + Win32 NVCPL + warning при сбое контейнера), `tests.rs` |
| [`uninstaller.rs`](../src/setup_rust/src/uninstaller.rs) | Автодетект запуска как `uninstaller.exe` (и пропуск распаковки `OFB1` в `--uninstall`), безопасное удаление OEM через `pnputil` **до** сноса Win32 NVCPL/PhysX (с рестартом `NVDisplay.ContainerLocalSystem` при сбое OEM), очистка плагинов/NVI, кэшей (с сохранением `CUDA`/`Nsight`), нативное удаление сертификата и `EacWhqlCatalogName` из `CatRoot`, восстановление Windows Update и самоочистка |
| [`gpu.rs`](../src/setup_rust/src/gpu.rs) | Отделение PCI Display GPU от Audio/USB-C, проверка `ProviderName == NVIDIA` на всех здоровых GPU и `Vec<String>` версий для mixed-branch multi-GPU, скоринг `HWID`, защита OEM INF мутантов по `RM1457588=1`, поиск OEM INF по маркерам из `build_profile.json` |
| [`physx_manifest.rs`](../src/setup_rust/src/physx_manifest.rs) | Декларативная установка/удаление PhysX-библиотек, allowlist `safe_physx_reg_root` для реестра `x86`/`x64` при установке и удалении, дедуплицированная деинсталляция MSI и безопасное обновление `PATH` |
| [`win32/`](../src/setup_rust/src/win32/mod.rs) | Win32-примитивы: `ffi.rs` (CryptoAPI + Toolhelp + `SetDefaultDllDirectories`), `registry.rs` (`RegView`), `process.rs` (`CREATE_SUSPENDED` + Job Object, `FILE_SHARE_READ \| FILE_SHARE_DELETE` для логов, `remove_dir_all_clearing_readonly`, службы), `devnode.rs` (SetupAPI/MSI/пути `DriverStore`), `mod.rs`, `tests.rs` |
| [`shortcut.rs`](../src/setup_rust/src/shortcut.rs) | Создание и адресная очистка известных `.lnk`-ярлыков NVCPL/NVPI через COM `IShellLinkW` с RAII COM-гардами и проверкой `HRESULT` |
| [`slides.rs`](../src/setup_rust/src/slides.rs) | Встроенный Cell-RLE декодер запечённого пака `data/showcase_v12.bin`, EN/RU локализация и перемешивание встроенных V12-слайдов |
| [`ofb_archive.rs`](../src/setup_rust/src/ofb_archive.rs) | Парсер PE/OFB1 оверлея (`;!@OFD@!1` + бинарный TOC), проверка `--verify`, `safe_join`/reparse guard, многопоточный pure-Rust Brotli-распаковщик (`Group 0..3`, `SeqFileState` без `set_len()`, `UnpackShared`), `cleanup_partial_unpack_dir` |
| [`ui/`](../src/setup_rust/src/ui/mod.rs) | Модульный Win32 GDI/GDI+ интерфейс (`mod.rs` с рецентровкой по `WM_DISPLAYCHANGE`, точными CRT-токенами `uninst_crt_token`, логированием ошибок и `unpack_error` в `--report-json`, `state.rs` без перезаписи `skip_physx`/`skip_vcpp` на UI-поллинге, `gdi.rs`, `sidebar.rs`, `screens.rs`, `showcase_v12.rs`, `mascot_physics.rs`, `mascot_render.rs`, `tests.rs`) |

### Порядок шагов установки (`installer::run_install`)

1. Предвалидация (`validate_core_inputs` / `validate_package_inputs` — проверяет `Display.NVCPL`, `HDAudio`, `NVProfileInspector` и `PhysX` до старта стадий), проверка безопасного режима Windows (блокировка при Safe Mode) и неразрушающая остановка активных процессов/служб (`stop_processes_and_services_pre_stage`).
2. Проверка совпадения `FrankenDriver\FrankenDriver.cer` с Authenticode-подписью `setup.exe`/каталога (`verify_package_cer_and_thumbprint`) и нативный импорт через `crypt32.dll` (`CertOpenStore` / `CertAddCertificateContextToStore`) в хранилища (`Root`, `CA`, `TrustedPublisher`; ошибка `Root` или `TrustedPublisher` останавливает установку).
3. Предварительная настройка политик до запуска PnP: только `DisableLoad=1` для плагинов контейнера (`_nvtopps`, `NvTopps`, `_DisplayDriverRAS`, `NvProfileUpdaterPlugin`, `_NvGSTPlugin`) с сохранением `UndoOp` на откат.
4. Проверка/staging выбранного видеодрайвера в `DriverStore` (`pnputil /add-driver <inf>`, лимит 120 с): при замене на другую версию/сторонний драйвер выполняется резервный экспорт прежних Display OEM INF через `pnputil /export-driver` (при `--clean` или повторном апгрейде без смены пакета вместо долгого экспорта используются пути прежних INF из `DriverStore\FileRepository`; хотфикс-даунгрейды сверяются по `openfranken_installed_version`).
5. Удаление legacy `VulkanRT` (перед PnP), при `--clean` — снос прежних Display OEM (`display_only=true`) и установка `pnputil /add-driver <inf> /install` (таймаут 600 с). При обычном апгрейде без `--clean` прежние OEM не удаляются до успешной финализации установки.
6. **Верификация (`confirm_display_install`), пост-установочная очистка и USB-C PPC:** проверка devnode Display GPU (`ProviderName == NVIDIA` на всех здоровых GPU и совпадение целевой версии хотя бы на одном в mixed-branch multi-GPU + файлы `System32`, если ребут не требуется; `Code 52` / `Code 43` с откатом; `Code 14` = запрос ребута, `Code 22` отключённой второй GPU допускается); далее `cleanup_legacy_and_caches` (в `Clean Install` — чистка старого `PhysX`, каталогов, конфликтных `ARP` и блоат-ключей реестра с сохранением `[AddReg]` нового драйвера и `CUDA`/`Nsight`/`cuDNN`), условный перезапуск `NVDisplay.ContainerLocalSystem` на non-clean апгрейде (`0 мс` при OFD->OFD), `NGXCore` (`nvngx_update.exe`, таймаут 1 с), MSI-прерывания, `ROOT\NVMODULETRACKER` / `ROOT\NVVHCI` и `PPC\nvppc.inf` (при наличии VirtualLink RTX 20xx).
7. Установка периферийных INF (`PPC\nvppc.inf`, `HDAudio\nvhda.inf`, таймаут 60 с): при `3010` (напр., занятом аудиоустройстве `CR_REMOVE_VETOED`), если видеодрайвер уже активен (`Problem=0`), `install_optional_inf_group` не эскалирует ребут всей системы и фиксирует отложенную активацию в примечании/логе.
8. Декларативное развёртывание `PhysX` через `physx_manifest.json` и установка **NVIDIA Profile Inspector** (версия задаётся в [`data/build_profile.json`](../data/build_profile.json); отмечен по умолчанию, отключается ключом `--no-nvpi`).
9. Фоновый overlap недостающих **VC++ Redistributable 2015–2022 (`x64`/`x86`)** (параллельно с NVPI, политикой Windows Update, `Display.NVCPL` и ARP), установка классической **Win32 Панели управления (`Display.NVCPL`)** (бэкап прежней при апгрейде и откат удаления при новой установке, деплой в `Control Panel Client`, `App Paths` / контекстное меню / ярлыки, удаление Store AppX `NVIDIAControlPanel`, запуск `NVDisplay.ContainerLocalSystem` с warning в отчёт при сбое на активном GPU).
10. Копирование `%ProgramFiles%\OpenFrankenDriver\uninstaller.exe`, регистрация в ARP (`EstimatedSize`, `BlockWuApplied`, `Install*`, `CertThumbprint`), при обычном апгрейде — очистка конфликтных официальных ARP-записей только после успешной регистрации (`cleanup_official_arp_entries`), фиксация транзакции `txn.commit()` и затем — без `--clean` и `3010` pending reboot — безопасное удаление прежних OEM INF. После выхода `setup.exe` папка с маркером `.ofd_sfx_unpack` удаляется автоматически (через retry-очистку либо `MoveFileExW` при перезагрузке).

---

## 6. Автономная Win32 Панель управления (`Display.NVCPL`)

Современные DCH-драйверы по умолчанию не содержат классической Win32-панели управления и устанавливают её только через Microsoft Store. На урезанных сборках Windows / LTSC без Store панель управления отсутствует полностью.

Сборка извлекает Win32-бинари и транзитивные DLL из `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle`, а `setup.exe` разворачивает их напрямую в `C:\Program Files\NVIDIA Corporation\Control Panel Client\`, прописывает `App Paths`, пункт контекстного меню рабочего стола и ярлыки на рабочем столе и в меню «Пуск».

---

## 7. Автотесты и контроль качества

- **Rust (`cargo test --workspace`):** `ofd_core` (CLI, `OwnedHandle`, DPI, `retry_io`), `open_franken_setup` (`ofb_archive` PE/OFB1 оверлей, Brotli CRC32, path-traversal guard, приоритетные группы; детерминированные `VirtualOps`-тесты установки/откатов + барьеры распаковки + дымовой рендер UI и стадии `РАСПАКОВКА` в memory DC).
- **Python (`python -m unittest discover -s tests -v -b`):** доменные наборы [`test_inf_inject.py`](../tests/test_inf_inject.py), [`test_packaging.py`](../tests/test_packaging.py), [`test_build_release.py`](../tests/test_build_release.py), [`test_docs_sync.py`](../tests/test_docs_sync.py), [`test_ofb_pack.py`](../tests/test_ofb_pack.py) (общие фикстуры в [`pipeline_helpers.py`](../tests/pipeline_helpers.py)), включая реальный прогон `--unpacked-dir` через `build.run_build`.
- **Документация и стенд:** [`sync_release_docs.py`](../scripts/sync_release_docs.py) (`--check` сверяет SSOT, README, `SUPPORTED_DEVICES.md` и SVG), `release.py` валидирует готовый `.exe` через `OFB1` TOC (`ofb_pack.inspect_ofb`) и headless CLI (`--verify`, и пробросом `--package-dir <unpack_dir>` на `--validate-package` / `--dry-run` / `--dry-run --clean` / `--uninstall --dry-run`), а [`vhd_verify.py`](../scripts/vhd_verify.py) обеспечивает полную живую проверку на чистых Windows 10/11 VHD (clean install и `--upgrade`, с поддержкой `3010`-перезагрузки).
