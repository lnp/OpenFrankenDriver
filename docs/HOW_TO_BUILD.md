# Инструкция по самостоятельной сборке (v2)

OpenFrankenDriver v2 позволяет взять любой чистый официальный пакет драйверов NVIDIA DCH WHQL с [nvidia.com](https://www.nvidia.com/drivers) и собрать из открытых исходников автономный подписанный инсталлятор на базе **Rust + Win32 SetupAPI** без `NVI2`, `NVIDIA App` и телеметрии.

---

## 1. Необходимые зависимости (Windows x64)

- **Python 3.10+** — все скрипты сборки (`inf_utils.py`, `audit_guards.py`, `nvcpl_pkg.py`, `prune.py`, `physx_pkg.py`, `signing.py`, `rust_build.py`, `smoke_check.py`, `build.py`, `release.py`, `vhd_verify.py` и др.) используют только стандартную библиотеку Python (`Pillow` больше не требуется). Для оффлайн-перепаковки витрины `showcase_v12.bin` служит dev-скрипт [`tools/pack_showcase_v12.py`](../tools/pack_showcase_v12.py).
- **Rust (`rustup` / `cargo` / `rustc` MSVC)** — для компиляции Rust-воркспейса [`src/Cargo.toml`](../src/Cargo.toml): общей библиотеки (`src/crates/ofd_core`) и единого установщика (`src/setup_rust`, с `[profile.release.package.*]` `opt-level = 3` для `open_franken_setup`, `brotli-decompressor`, `crc32fast`) со статическим CRT (зафиксировано в [`src/.cargo/config.toml`](../src/.cargo/config.toml)).
- **7-Zip** (`C:\Program Files\7-Zip\7z.exe`) — для первичной распаковки официального установщика NVIDIA (шаг `[1/8]`); упаковка итогового `.exe` выполняется через [`scripts/ofb_pack.py`](../scripts/ofb_pack.py) (`OFB1` + `Brotli q=7`, авто-делегация в `uv run [--offline] --with brotli` при отсутствии глобального `brotli`).
- **Windows 10/11 SDK** (`rc.exe`, `makecat.exe` и `signtool.exe`), **Visual Studio Build Tools** (линковщик MSVC для Rust) и опционально **WDK** (`infverif.exe` для расширенной проверки INF; при отсутствии WDK `smoke_check.py` выполняет все статические проверки с предупреждением).

> `src/setup_rust/build.rs` (`open_franken_setup`) автоматически ищет `rc.exe`, а `scripts/build.py` автоматически определяет `7z.exe`, `signtool.exe` и `makecat.exe` (или принимает их через `--seven-zip`, `--signtool`, `--makecat`). Для полностью автономной сборки без сети передавайте `--offline` (использует локальные кэши Cargo/`uv`/NVPI и подпись без TSA).

---

## 2. Подготовка сертификата подписи

Если собственный сертификат ещё не создан, `scripts/build.py` проверяет `certs/OpenFrankenDriver.pfx` (или резервный `../FrankenDriver_Local.pfx`) и при отсутствии автоматически сгенерирует пару `certs/OpenFrankenDriver.pfx` и `certs/OpenFrankenDriver.cer` с помощью [create_cert.ps1](../scripts/create_cert.ps1) (пароль по умолчанию: `1234`, изменяется через `--pfx-pass`). **На первом запуске `build.py` (если сертификата ещё нет) запускайте терминал от имени Администратора**, чтобы `certutil` сразу добавил сертификат в системные хранилища `Root` / `TrustedPublisher`.

Для ручного перевыпуска сертификата (от имени Администратора, чтобы `certutil` добавил его в `Root` / `TrustedPublisher`):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\create_cert.ps1
```

Сертификаты `.pfx` с приватным ключом добавлены в `.gitignore` и никогда не попадают в репозиторий. Чтобы передать собственный сертификат, используйте флаги `--pfx` и `--pfx-pass`.

---

## 3. Автоматическая сборка (Рекомендуется)

Поместите официальный чистый установщик NVIDIA в удобную папку (или рядом с репозиторием) и выполните:

```cmd
python scripts\build.py --nvidia-exe "путь\к\официальному_драйверу.exe"
```

### Что делает `scripts/build.py` по этапам

1. **Распаковка исходного пакета (`[1/8]`):** За один проход извлекает содержимое официального установщика NVIDIA через `7z.exe` во временный каталог `<work-dir>\driver_unpacked` (при передаче `--unpacked-dir` шаг распаковки пропускается).
2. **Патчинг INF, Phase Guard и PhysX-манифест (`[2/8]`):**
   - Вызывает [`scripts/inject.py`](../scripts/inject.py): автоопределяет кодировку INF (UTF-16LE / UTF-8 BOM / `latin1`), проверяет целостность `devices.json` и коллизии со стоковым `nv_dispi.inf`, находит `ntamd64`-таблицы через `[Manufacturer]` (с fallback на `[NVIDIA_Devices.NTamd64*]`) и сопоставляет доноров из `templates` (`donor` -> `fallbacks` -> базовый префикс `VEN+DEV`), внедряет 70 Hardware ID, вставляет строки внутрь `[Strings]` и гарантирует `HKR,,RM1457588,%REG_DWORD%,1` для снятия Ошибки 43.
   - Запускает **NVI Phase Guard** и радар `625.xx+` ([`audit_guards.py`](../scripts/audit_guards.py)): проверяет whitelist-ы фаз активных/транслируемых `.nvi`-манифестов (`PhysX.nvi`, `MSVCRT/*.nvi`, `HDAudio.nvi`, `PPC/USBC.nvi` и неперечисленных `.nvi`; удаляемый `DisplayDriver.nvi` не блокирует сборку; для принудительного обхода предусмотрен `--ignore-phase-guard`), а также предупреждает о неизвестных плагинах `Display.NvContainer\plugins` (не входящих в `prune.keep_container_plugins` / `prune.strip_container_plugins`) и новых верхних каталогах (вне `prune.keep_top_dirs` / `prune.remove_top_dirs`).
   - Извлекает точные версии компонентов драйвера/HD Audio/PhysX и парсит `PhysX\PhysX.nvi` в декларативный `PhysX\physx_manifest.json` (обработка в Rust — [`physx_manifest.rs`](../src/setup_rust/src/physx_manifest.rs)).
3. **Сертификат, Win32 Панель управления и чистка `Display.Driver` (`[3/8]`):**
   - Копирует `.cer`-сертификат в `FrankenDriver\FrankenDriver.cer`, извлекает автономные файлы `nvcplui.exe`, `nvcpluir.dll`, `nvImage.dll`, `NvGpuUtilization.exe` и `EULA.txt` из `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle` (через [`nvcpl_pkg.py`](../scripts/nvcpl_pkg.py), с проверкой PE-импортов и `DELAY_IMPORT`, приоритет локалей `root > en-US`) в `Display.NVCPL\` и удаляет исходный Store-пакет.
   - Вызывает `prune_display_driver` ([`scripts/prune.py`](../scripts/prune.py), с поддержкой UTF-16LE / UTF-8 BOM / `latin1` INF): удаляет мёртвые файлы NVI2 (`DisplayDriver.nvi`, `DisplayDriverExt.dll`, `DisplayDriverExt64.dll`), телеметрию (`NvTelemetry64.dll`, `_nvtopps.dll`, `nvtopps.db3`, `nvprofileupdaterplugin.dll`, `_DisplayDriverRAS.dll` и их `.p_`/`.pb_`/`.??_` сжатые версии), ~610–640 МБ Linux/WSL2 GPU-библиотек (`*.so*`, ELF `nvidia-smi` / `nvidia-ngx-updater`), а также вычищает висячие `CopyINF` и упоминания удалённых файлов из `SourceDisksFiles`/`CopyFiles`/`UserModeDriverNameWsl` во всех остающихся `Display.Driver\*.inf`. Ноутбучные OEM `.inf` удаляются по умолчанию (флаг `--keep-oem-infs` сохраняет их; `--keep-wsl` сохраняет WSL2-библиотеки). Сразу после чистки `build.py` прогоняет ранний INF-гейт (`smoke_check.validate_package_infs`) — до долгой генерации каталога и компиляции Rust.
4. **Каталог безопасности (`[4/8]`):** Временно разворачивает сжатые `.dl_` / `.ex_` / `.sy_` (по `[SourceDisksFiles*]`) через системный `expand.exe`, строит `nv_disp.cdf` (`CatalogVersion=2`, `HashAlgorithms=SHA256`) по всем файлам `Display.Driver`, компилирует `nv_disp.cat` через `makecat.exe` и подписывает каталог через [`signing.py`](../scripts/signing.py) (RFC3161 DigiCert/Sectigo/GlobalSign либо чистый SHA256 без TSA при `--offline`; очистка `nv_disp.cdf` гарантирована через `try/finally`).
5. **Кешируемая компиляция Rust `setup.exe` / `uninstaller.exe`, обрезка и метаданные (`[5/8]`):**
   - Получает `setup.exe` через [`rust_build.py`](../scripts/rust_build.py): использует content-hash кеш `build_cache/engine/<hash>/` для `open_franken_setup` со штампом пройденных тестов (или `--prebuilt-engine`, или принудительную пересборку `--rebuild-engine`), встроенной V12-анимацией [`data/showcase_v12.bin`](../data/showcase_v12.bin), затем подписывает и кладёт чистую копию внутрь пакета как `uninstaller.exe` (`Group 0` bootstrap).
   - Оставляет только рабочие каталоги (`Display.Driver`, `Display.NVCPL`, `HDAudio`, `PhysX`, `MSVCRT`, `PPC`, `FrankenDriver`, `NVProfileInspector`, `Showcase`) и `uninstaller.exe` — полностью вырезает `NVI2`, `NvApp`, `ShadowPlay`, `FrameViewSDK`, `NvContainer` и `NvTelemetry`.
   - Загружает и проверяет по SHA-256 **NVIDIA Profile Inspector v3.0.2.1** (постоянный кеш `./build_cache` / `--cache-dir`) и формирует декларативный `Showcase\package_meta.json` (встроенная V12-анимация уже запечена внутри `setup.exe`, JPEG-кеш больше не используется).
6. **Pre-pack Smoke Check (`[6/8]`):** Выполняется [`smoke_check.py`](../scripts/smoke_check.py): статические проверки INF (`validate_package_infs`) уже выполнены на шаге `[3/8]`, при наличии WDK прогоняет `infverif.exe` (автопоиск в `Windows Kits\10\Tools\*\x64`, рядом с `makecat.exe` или `--infverif`), проверяет цифровую подпись `nv_disp.cat` и `uninstaller.exe` (`signtool verify /pa`), структуру и файлы `physx_manifest.json`, `vc_redist`/`Display.NVCPL` из `package_meta.json` и отсутствие запрещённых директорий/`*.nvi`.
7. **Единый бинарник `setup.exe` + `OFB1` Brotli-оверлей (`[7/8]`):** Берёт неподписанный `setup.exe` (`open_franken_setup` в `--release`), дописывает блок метаданных `;!@OFD@!1 ... ;!@OFD_END@!`, упаковывает распакованный пакет через `ofb_pack.py` в чанки `OFB1` (`Group 0..3`, `Brotli q=7`) и объединяет в монолитный `.exe`.
8. **Финальная подпись (`[8/8]`):** Подписывает готовый `OpenFrankenDriver_v2_Beta_<ver>.exe` с меткой времени RFC3161 и верифицирует через `signtool verify /pa`.

---

## 4. Ручное выполнение ключевых этапов (CLI)

Если нужно отладить или прогнать отдельные этапы без полного пайплайна `build.py`:

```powershell
# 1. Распаковка официального драйвера NVIDIA и проверка/инъекция ID в nv_dispi.inf
"C:\Program Files\7-Zip\7z.exe" x "621.47-desktop-win10-win11-64bit-international-dch-whql.exe" -obuild_temp\driver_unpacked -y
python scripts\inject.py build_temp\driver_unpacked\Display.Driver\nv_dispi.inf --dry-run
python scripts\inject.py build_temp\driver_unpacked\Display.Driver\nv_dispi.inf

# 2. Сборка и подпись пересобранного каталога безопасности (если изменяли Display.Driver)
makecat -v build_temp\driver_unpacked\Display.Driver\nv_disp.cdf
signtool sign /f certs\OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 build_temp\driver_unpacked\Display.Driver\nv_disp.cat

# 3. Компиляция единого Rust-установщика (release + статический CRT из src/.cargo/config.toml)
cargo build --manifest-path src\Cargo.toml --release -p open_franken_setup

# 4. Упаковка подготовленного каталога драйвера в поток OFB1 (Brotli q=7)
python scripts\ofb_pack.py build_temp\driver_unpacked build_temp\payload.ofb --quality 7

# 5. Склейка неподписанного setup.exe + блока ;!@OFD@!1 + OFB1 и финальная подпись
$meta = ";!@OFD@!1`r`nversion=621.47`r`ninstall_dir=%SystemDrive%\NVIDIA\OpenFrankenDriver\621.47`r`n;!@OFD_END@!`r`n"
[IO.File]::WriteAllText("build_temp\ofd_meta.txt", $meta, [Text.UTF8Encoding]::new($false))
cmd /c copy /b src\target\release\setup.exe + build_temp\ofd_meta.txt + build_temp\payload.ofb OpenFrankenDriver_v2_Beta_621.47.exe
signtool sign /f certs\OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 OpenFrankenDriver_v2_Beta_621.47.exe
signtool verify /pa OpenFrankenDriver_v2_Beta_621.47.exe
```

*(Полноценная очистка `Display.Driver` через `prune.py`, извлечение Win32 `Display.NVCPL`, `Phase Guard` и генерация `nv_disp.cdf` / `package_meta.json` реализуются модульно внутри `scripts/build.py`.)*

---

## 5. Обновление под новые версии драйверов NVIDIA (`625.xx+`)

1. **Быстрый префлайт-аудит без сборки (`--audit-only`):**
   ```cmd
   python scripts\build.py --audit-only --nvidia-exe "путь\к\новому_драйверу.exe" --keep-work
   ```
   Проверьте вывод **NVI Phase Guard**, **Container Plugin Guard**, пропуски шаблонов по таблицам ОС (`partial_build_skips`) и **NVCPL PE imports**. При появлении новых фаз/плагинов или смене ID доноров обновите [`data/build_profile.json`](../data/build_profile.json) и [`data/devices.json`](../data/devices.json) — переписывать Rust-код для рутинного обновления драйвера не требуется.
2. **Быстрая сборка из уже распакованной папки (`--unpacked-dir`, без повторного `7z x`):**
   ```cmd
   python scripts\build.py --unpacked-dir build_temp\driver_unpacked --output "C:\drivers\OpenFrankenDriver_v2_Beta_<ver>.exe"
   ```
   *(Флаг `--unpacked-dir` также поддерживается в `scripts/release.py`.)*

---

## 6. Релизный пайплайн, тесты, VHD-стенд и публикация

```cmd
python scripts\release.py --nvidia-exe C:\drivers\621.47-desktop-win10-win11-64bit-international-dch-whql.exe --output C:\drivers\OpenFrankenDriver_v2_Beta_621.47.exe
```

- `release.py` прогоняет `cargo test --workspace` (включая `VirtualOps`, `ofb_archive` и дымовые тесты рендера UI в memory DC; при неизменном хэше движка кэш помечается штампом `.tested` и повторно не гоняется без `--force-rust-tests`) и Python-тесты (`python -m unittest discover -s tests -v -b`: `test_inf_inject.py`, `test_packaging.py`, `test_build_release.py`, `test_docs_sync.py`, `test_ofb_pack.py`), вызывает `build.run_build`, проверяет `OFB1` TOC (`ofb_pack.inspect_ofb`) + headless `--verify` / `--validate-package` / `--dry-run` / `--dry-run --clean` на самом итоговом `.exe` и пишет `<exe>.release.json` + болванку `<exe>.release_notes.md`.
- Для ручного прогона без пересборки пакета:
  ```powershell
  cargo test --manifest-path src\Cargo.toml --workspace; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; python -m unittest discover -s tests -v -b; if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }; python scripts\sync_release_docs.py --check
  ```
  *(Для замера реальной скорости `OFB1`/`Brotli` распаковки запускайте `verify_real_monolithic_exe_extracts` только в `--release`: `$env:OFD_TEST_EXE = "..."; cargo test --manifest-path src\Cargo.toml --release --offline -p open_franken_setup ofb_archive::tests::verify_real_monolithic_exe_extracts -- --ignored --nocapture`.)*
- Живой VHD-тест (из терминала Администратора):
  - `python scripts\vhd_verify.py prepare --target all` *(откатит `TestWin.vhd`/`TestWin10.vhd` от clean-родителей и поставит `RunOnce` для свежего `.exe`; при коде возврата `3010` гостевой скрипт автоматически ставит `phase2.flag`, перезагружает ВМ/VHD и после ребута довыполняет `--verify-installed` и `--uninstall`; поддерживаются `--target win11` / `--target win10` / `--no-uninstall-after`)*;
  - после прохождения фаз в тестовых ОС и возврата на хост: `python scripts\vhd_verify.py collect --target all` *(скопирует `vhd_verify_report.txt` + `setup_install.log`/`setup.log` и напечатает вердикт `PASS`/`FAIL`)*.
- После загрузки `.exe` обновите ссылки v2 и SVG (работает с любым URL без изменения блока `v1 Stable`): `python scripts\sync_release_docs.py --exe "<путь_к_exe>" --download-url "<url>"`.
