# Инструкция по самостоятельной сборке (v2)

OpenFrankenDriver v2 позволяет взять любой чистый официальный пакет драйверов NVIDIA DCH WHQL с [nvidia.com](https://www.nvidia.com/drivers) и собрать из открытых исходников автономный подписанный инсталлятор на базе **Rust + Win32 SetupAPI** без `NVI2`, `NVIDIA App` и телеметрии.

---

## 1. Необходимые зависимости (Windows x64)

- **Python 3.10+** — все скрипты сборки (`inf_utils.py`, `audit_guards.py`, `nvcpl_pkg.py`, `prune.py`, `physx_pkg.py`, `signing.py`, `rust_build.py`, `smoke_check.py`, `build.py`, `release.py`, `vhd_verify.py` и др.) используют только стандартную библиотеку Python (`Pillow` больше не требуется). Для оффлайн-перепаковки витрины `showcase_v12.bin` служит dev-скрипт [`tools/pack_showcase_v12.py`](../tools/pack_showcase_v12.py).
- **Rust (`rustup` / `cargo` / `rustc` MSVC)** — для компиляции Rust-воркспейса [`src/Cargo.toml`](../src/Cargo.toml): общей библиотеки (`src/crates/ofd_core`) и единого установщика (`src/setup_rust`, с `[profile.release.package.*]` `opt-level = 3` для `open_franken_setup`, `brotli-decompressor`, `crc32fast`), статическим CRT ([`src/.cargo/config.toml`](../src/.cargo/config.toml)), `/DEPENDENTLOADFLAG:0x800` ([`build.rs`](../src/setup_rust/build.rs)) и `--remap-path-prefix` / `/PDBALTPATH:%_PDB%` ([`rust_build.py`](../scripts/rust_build.py)).
- **7-Zip** (`C:\Program Files\7-Zip\7z.exe`) — для первичной распаковки официального установщика NVIDIA (шаг `[1/8]`); упаковка итогового `.exe` выполняется через [`scripts/ofb_pack.py`](../scripts/ofb_pack.py) (`OFB1` + `Brotli q=7`, чанки `32 MiB`, `lgwin=24`, авто-делегация в `uv run [--offline] --with brotli` при отсутствии глобального `brotli`).
- **Windows 10/11 SDK** (`rc.exe`, `makecat.exe` и `signtool.exe`), **Visual Studio Build Tools** (линковщик MSVC для Rust) и опционально **WDK** (`infverif.exe` для расширенной проверки INF; при отсутствии WDK `smoke_check.py` выполняет все статические проверки с предупреждением).

> `src/setup_rust/build.rs` (`open_franken_setup`) автоматически ищет `rc.exe`, а `scripts/build.py` автоматически определяет `7z.exe`, `signtool.exe` и `makecat.exe` (или принимает их через `--seven-zip`, `--signtool`, `--makecat`). Для полностью автономной сборки без сети передавайте `--offline` (использует локальные кэши Cargo/`uv`/NVPI и подпись без TSA).

---

## 2. Подготовка сертификата подписи

Если собственный сертификат ещё не создан, `scripts/build.py` проверяет `certs/OpenFrankenDriver.pfx` (или резервный `../FrankenDriver_Local.pfx`) и при отсутствии автоматически сгенерирует пару `certs/OpenFrankenDriver.pfx` и `certs/OpenFrankenDriver.cer` с помощью [create_cert.ps1](../scripts/create_cert.ps1) (пароль по умолчанию: `1234`, изменяется через `--pfx-pass`). **На первом запуске `build.py` (если сертификата ещё нет) запускайте терминал от имени Администратора**, чтобы `certutil` сразу добавил сертификат в системные хранилища `Root` / `TrustedPublisher`.

Для ручного перевыпуска сертификата (от имени Администратора, чтобы `certutil` добавил его в `Root` / `TrustedPublisher`):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\create_cert.ps1
```

Ключи и артефакты сборки (`*.pfx`, `*.key`, `*.pvk`, `*.p12`, `*.pem`, `certs/`, `rel_cache/`, `*.release.json`, `*.release_notes.md`) добавлены в `.gitignore` и не попадают в репозиторий; пароль PFX в скриптах пробрасывается в PowerShell через `OFD_PFX_PASS`. Чтобы передать собственный сертификат, используйте флаги `--pfx` и `--pfx-pass`.

---

## 3. Автоматическая сборка (Рекомендуется)

Поместите официальный чистый установщик NVIDIA в удобную папку (или рядом с репозиторием) и выполните:

```cmd
python scripts\build.py --nvidia-exe "путь\к\официальному_драйверу.exe"
```

### Что делает `scripts/build.py` по этапам

1. **Распаковка исходного пакета (`[1/8]`):** Селективно (`7z x -i!`) извлекает только нужные подпапки по `prune.keep_top_dirs` из [`data/build_profile.json`](../data/build_profile.json) (сразу пропуская bloat-папки вроде `NVI2`/`NvApp` и `-x!Display.Driver\*.so*`, если не передан `--keep-wsl`) во временный каталог `<work-dir>\driver_unpacked` (при передаче `--unpacked-dir` шаг распаковки пропускается).
2. **Патчинг INF, Phase Guard и PhysX-манифест (`[2/8]`):**
   - Вызывает [`scripts/inject.py`](../scripts/inject.py): автоопределяет кодировку INF (UTF-16LE / UTF-8 BOM / `latin1`), проверяет целостность `devices.json` и коллизии со стоковым `nv_dispi.inf`, находит `ntamd64`-таблицы через `[Manufacturer]` (с fallback на `[NVIDIA_Devices.NTamd64*]`) и сопоставляет доноров из `templates` (`donor` -> `fallbacks` -> базовый префикс `VEN+DEV`), внедряет все активные Hardware ID из `devices.json`, вставляет строки внутрь `[Strings]` и гарантирует `HKR,,RM1457588,%REG_DWORD%,1` для снятия Ошибки 43 (остановка сборки при `partial_build_skips`, если не передан `--allow-partial-os-skip`).
   - Запускает гарды `625.xx+` ([`audit_guards.py`](../scripts/audit_guards.py)) как в обычной сборке, так и в `--audit-only` (в `--audit-only` возвращает ненулевой код при блокирующих алертах и берёт глобы NVCPL из `profile["nvcpl"]["appx_globs"]`): проверяет новые верхнеуровневые папки (`--ignore-top-guard`), пустой/отсутствующий или содержащий неизвестные файлы `Display.NvContainer\plugins` (`--ignore-plugin-guard`), фазы исполняемого `PhysX\PhysX.nvi` и наличие `PhysX.nvi` при папке `PhysX/` (`--ignore-phase-guard`), парсит `MSVCRT/*.nvi` (по `phase`/`name`, без `${{` и лишних `.exe`), выводит не-exact `donor_modes`, дополнительные `nv_disp*.inf` и пропущенные `"optional": true` шаблоны GPU.
   - Извлекает точные версии компонентов драйвера/HD Audio/PhysX и парсит `PhysX\PhysX.nvi` в декларативный `PhysX\physx_manifest.json` (если папка `PhysX` отсутствует в дистрибутиве, шаг корректно пропускается; обработка в Rust — [`physx_manifest.rs`](../src/setup_rust/src/physx_manifest.rs)).
3. **Сертификат, Win32 Панель управления и чистка `Display.Driver` (`[3/8]`):**
   - Копирует `.cer`-сертификат в `FrankenDriver\FrankenDriver.cer`, извлекает автономные файлы и транзитивные DLL из `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle` (через [`nvcpl_pkg.py`](../scripts/nvcpl_pkg.py), с проверкой PE-импортов по детерминированному списку Win32 DLL и системной `%SystemRoot%\System32` без `nv*`/`cuda*`, `DELAY_IMPORT` и приоритетом локалей `root > en-US`) в `Display.NVCPL\` и удаляет исходный Store-пакет.
   - Вызывает `prune_display_driver` ([`scripts/prune.py`](../scripts/prune.py), с поддержкой UTF-16LE / UTF-8 BOM / `latin1` INF) и `apply_top_dir_trim`: удаляет мёртвые файлы NVI2 (`DisplayDriver.nvi`, `DisplayDriverExt.dll`, `DisplayDriverExt64.dll`), телеметрию (`NvTelemetry64.dll`, `_nvtopps.dll`, `nvtopps.db3`, `nvprofileupdaterplugin.dll`, `_DisplayDriverRAS.dll`, `_NvGSTPlugin.dll` и их `.p_`/`.pb_`/`.??_` сжатые версии), ~610–640 МБ Linux/WSL2 GPU-библиотек (`*.so*`, ELF `nvidia-smi` / `nvidia-ngx-updater`), а также неиспользуемые верхние каталоги (`NvTelemetry`, `NvApp`, `FrameViewSDK`, `ShadowPlay` и др.), очищая висячие `CopyINF`, `[SignatureAttributes]`, `AddSoftware` и упоминания удалённых файлов из `SourceDisksFiles`/`CopyFiles`/`UserModeDriverNameWsl` во всех остающихся `Display.Driver\*.inf`. Ноутбучные OEM `.inf` удаляются по умолчанию (флаг `--keep-oem-infs` сохраняет их; `--keep-wsl` сохраняет WSL2-библиотеки). Сразу после чистки `build.py` прогоняет ранний INF-гейт (`smoke_check.validate_package_infs`) — до долгой генерации каталога и компиляции Rust.
4. **Каталог безопасности (`[4/8]`):** Сохраняет оригинальный Microsoft WHQL-каталог в `FrankenDriver\nv_disp_whql_orig.cat` (для опционального режима совместимости с Easy Anti-Cheat), временно разворачивает сжатые `.dl_` / `.ex_` / `.sy_` (по `[SourceDisksFiles*]`) через системный `expand.exe`, строит не-PE `FrankenDriver\nv_disp_eac.cat` (без хешей `.dll`/`.sys`/`.exe`) и основной `nv_disp.cdf` (`CatalogVersion=2`, `HashAlgorithms=SHA256`) по всем файлам `Display.Driver`, компилирует через `makecat.exe` и подписывает через [`signing.py`](../scripts/signing.py) (RFC3161 DigiCert/Sectigo/GlobalSign либо чистый SHA256 без TSA при `--offline`, с кэшированием отпечатка сертификата в `build_cache/certs/*.verified.json`; очистка `nv_disp.cdf` гарантирована через `try/finally`).
5. **Кешируемая компиляция Rust `setup.exe` / `uninstaller.exe`, обрезка и метаданные (`[5/8]`):**
   - Получает `setup.exe` через [`rust_build.py`](../scripts/rust_build.py): использует content-hash кеш `build_cache/engine/<hash>/` для `open_franken_setup` (вкл. кэш-зависимость от `data/build_profile.json`, штамп пройденных тестов `.tested_<hash>.stamp` и кешированный подписанный `uninstaller_<cert>_<mode>.exe`), встроенную V12-анимацию [`data/showcase_v12.bin`](../data/showcase_v12.bin), и кладёт подписанную копию в корень пакета как `uninstaller.exe` (`Group 1 Core`).
   - Оставляет только рабочие каталоги (`Display.Driver`, `Display.NVCPL`, `HDAudio`, `PhysX`, `MSVCRT`, `PPC`, `FrankenDriver`, `NVProfileInspector`, `Showcase`) и `uninstaller.exe` — полностью вырезает `NVI2`, `NvApp`, `ShadowPlay`, `FrameViewSDK`, `NvContainer` и `NvTelemetry`.
   - Загружает и проверяет по SHA-256 **NVIDIA Profile Inspector** (версия и URL задаются в [`data/build_profile.json`](../data/build_profile.json); постоянный кеш `./build_cache` / `--cache-dir`) и формирует декларативный `Showcase\package_meta.json` (встроенная V12-анимация уже запечена внутри `setup.exe`, JPEG-кеш больше не используется).
6. **Pre-pack Smoke Check (`[6/8]`):** Выполняется [`smoke_check.py`](../scripts/smoke_check.py): статические проверки INF (`validate_package_infs` по `profile["inf_bypass_markers"]`) уже выполнены на шаге `[3/8]`, при наличии WDK прогоняет `infverif.exe` (автопоиск в `Windows Kits\10\Tools\*\x64`, рядом с `makecat.exe` или `--infverif`), проверяет цифровую подпись `nv_disp.cat` и `uninstaller.exe` (`signtool verify /v /pa` + offline leaf-SHA1 при `UntrustedRoot`), `physx_manifest.json` (если в пакете есть PhysX), `vc_redist` (без неучтённых `.exe` в `MSVCRT/`) / `Display.NVCPL` из `package_meta.json` и отсутствие запрещённых директорий/`*.nvi`.
7. **Единый бинарник `setup.exe` + `OFB1` Brotli-оверлей (`[7/8]`):** Берёт неподписанный `setup.exe` (`open_franken_setup` в `--release`) с блоком метаданных `;!@OFD@!1 ... ;!@OFD_END@!` и за один проход через `ofb_pack.py --prefix-file` (`Group 0..3`, `Brotli q=7`, чанки `32 MiB`, `lgwin=24`) дописывает сжатые чанки `OFB1` напрямую в итоговый `.exe` без записи промежуточного `payload.ofb`.
8. **Финальная подпись (`[8/8]`):** Подписывает готовый `OpenFrankenDriver_v2_<ver>.exe` с меткой времени RFC3161 и верифицирует через `signtool verify /pa`.

---

## 4. Ручное выполнение ключевых этапов (CLI)

Если нужно отладить или прогнать отдельные этапы без полного пайплайна `build.py`:

```powershell
# 1. Распаковка официального драйвера NVIDIA и проверка/инъекция ID в nv_dispi.inf
"C:\Program Files\7-Zip\7z.exe" x "621.47-desktop-win10-win11-64bit-international-dch-whql.exe" -obuild_temp\driver_unpacked -y
python scripts\inject.py build_temp\driver_unpacked\Display.Driver\nv_dispi.inf --dry-run
python scripts\inject.py build_temp\driver_unpacked\Display.Driver\nv_dispi.inf

# 2. Сборка и подпись пересобранного каталога безопасности
# (требует предварительного expand.exe для .dl_/.ex_/.sy_, генерации nv_disp.cdf и запуска из Display.Driver)
Push-Location build_temp\driver_unpacked\Display.Driver
makecat -v nv_disp.cdf
Pop-Location
signtool sign /f certs\OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 build_temp\driver_unpacked\Display.Driver\nv_disp.cat

# 3. Компиляция единого Rust-установщика (release + статический CRT из src/.cargo/config.toml)
cargo build --manifest-path src\Cargo.toml --release -p open_franken_setup
Copy-Item src\target\release\setup.exe build_temp\driver_unpacked\uninstaller.exe -Force
signtool sign /f certs\OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 build_temp\driver_unpacked\uninstaller.exe

# 4. Упаковка подготовленного каталога драйвера в поток OFB1 (по умолчанию: Brotli q=7, чанки 32 MiB, lgwin=24)
python scripts\ofb_pack.py build_temp\driver_unpacked build_temp\payload.ofb --quality 7

# 5. Склейка неподписанного setup.exe + блока ;!@OFD@!1 + OFB1 и финальная подпись
$meta = ";!@OFD@!1`r`nversion=621.47`r`ninstall_dir=%SystemDrive%\NVIDIA\OpenFrankenDriver\621.47`r`n;!@OFD_END@!`r`n"
[IO.File]::WriteAllText("build_temp\ofd_meta.txt", $meta, [Text.UTF8Encoding]::new($false))
cmd /c copy /b src\target\release\setup.exe + build_temp\ofd_meta.txt + build_temp\payload.ofb OpenFrankenDriver_v2.0.2_621.47.exe
signtool sign /f certs\OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 OpenFrankenDriver_v2.0.2_621.47.exe
signtool verify /pa OpenFrankenDriver_v2.0.2_621.47.exe
```

*(Полноценная очистка `Display.Driver` через `prune.py`, извлечение Win32 `Display.NVCPL`, `Phase Guard` и генерация `nv_disp.cdf` / `package_meta.json` реализуются модульно внутри `scripts/build.py`.)*

---

## 5. Обновление под новые версии драйверов NVIDIA (`625.xx+`)

1. **Быстрый префлайт-аудит без сборки (`--audit-only` — частичная распаковка в `build_temp\driver_audit`):**
   ```cmd
   python scripts\build.py --audit-only --nvidia-exe "путь\к\новому_драйверу.exe" --keep-work
   ```
   Проверьте вывод **NVI Phase Guard**, **Container Plugin Guard**, пропуски шаблонов по таблицам ОС (`partial_build_skips`) и **NVCPL PE imports**. При появлении новых фаз/плагинов или смене ID доноров обновите [`data/build_profile.json`](../data/build_profile.json) и [`data/devices.json`](../data/devices.json) — переписывать Rust-код для рутинного обновления драйвера не требуется.
2. **Быстрая сборка из полной распакованной папки (например, после `build.py --keep-work` в `build_temp\driver_unpacked` или ручного `7z x`) и быстрый тест-пак (`--brotli-quality 1`):**
   ```cmd
   python scripts\build.py --unpacked-dir build_temp\driver_unpacked --brotli-quality 1 --output "C:\drivers\OpenFrankenDriver_v2_<ver>_test.exe"
   ```
   *(Флаги `--unpacked-dir` и `--brotli-quality` также поддерживаются в `scripts/release.py`.)*

---

## 6. Релизный пайплайн, тесты, VHD-стенд и публикация

```cmd
python scripts\release.py --nvidia-exe C:\drivers\621.47-desktop-win10-win11-64bit-international-dch-whql.exe --output C:\drivers\OpenFrankenDriver_v2.0.2_621.47.exe
```

- `release.py` (по умолчанию требует консоль **Администратора**, если не передан `--no-headless-smoke`) прогоняет `cargo test --workspace --offline` (включая `VirtualOps`, `ofb_archive` и дымовые тесты рендера UI в memory DC; при неизменном хэше движка кэш помечается штампом `.tested_<hash>.stamp` и повторно не гоняется без `--force-rust-tests`) и Python-тесты (`python -m unittest discover -s tests -v -b`: `test_inf_inject.py`, `test_packaging.py`, `test_build_release.py`, `test_docs_sync.py`, `test_ofb_pack.py`), вызывает `build.run_build`, проверяет `OFB1` TOC (`ofb_pack.inspect_ofb`) + headless `--verify` и `--validate-package` / `--dry-run` / `--dry-run --clean` / `--uninstall --dry-run` с пробросом `--package-dir` на самом итоговом `.exe` и пишет `<exe>.release.json` + болванку `<exe>.release_notes.md`.
- Для ручного прогона без пересборки пакета:
  ```powershell
  cargo test --manifest-path src\Cargo.toml --workspace --offline; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; python -m unittest discover -s tests -v -b; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; python scripts\sync_release_docs.py --check
  ```
  *(Для замера реальной скорости `OFB1`/`Brotli` распаковки запускайте `verify_real_monolithic_exe_extracts` только в `--release`: `cargo test --manifest-path src\Cargo.toml --release --offline -p open_franken_setup ofb_archive::tests::verify_real_monolithic_exe_extracts -- --ignored --nocapture` — при желании можно переопределить путь через `$env:OFD_TEST_EXE`.)*
- Живой VHD-тест (из терминала Администратора):
  - `python scripts\vhd_verify.py prepare --target all` *(откатит `TestWin.vhd`/`TestWin10.vhd` от clean-родителей и поставит `RunOnce` для свежего `.exe`; при коде возврата `3010` гостевой скрипт автоматически ставит `phase2.flag`, перезагружает ВМ/VHD и после ребута довыполняет `--verify-installed` и `--uninstall`; поддерживаются `--target win11` / `--target win10` / `--upgrade` / `--no-uninstall-after`; кастомный `--vhd`/`--clean-vhd` принимается только с одиночным `--target`)*;
  - после прохождения фаз в тестовых ОС и возврата на хост: `python scripts\vhd_verify.py collect --target all` *(скопирует `vhd_verify_report.txt`, `report_*.json` и `setup_install.log`/`setup.log` и напечатает вердикт `PASS`/`FAIL`, требуя успешный `--uninstall` и чистый ARP при `EXPECT_UNINSTALL=1`)*.
- После загрузки `.exe` обновите ссылки v2, SVG и `<exe>.release_notes.md` (работает с любым URL без изменения блока `v1 Stable`): `python scripts\sync_release_docs.py --exe "<путь_к_exe>" --download-url "<url>"`.
