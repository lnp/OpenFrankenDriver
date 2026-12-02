# Инструкция по самостоятельной сборке (v2)

OpenFrankenDriver v2 позволяет взять любой чистый официальный пакет драйверов NVIDIA DCH WHQL с [nvidia.com](https://www.nvidia.com/drivers) и собрать из открытых исходников автономный подписанный инсталлятор на базе **Rust + Win32 SetupAPI** без `NVI2`, `NVIDIA App` и телеметрии.

---

## 1. Необходимые зависимости (Windows x64)

- **Python 3.10+** — все скрипты сборки (`inf_utils.py`, `audit_guards.py`, `nvcpl_pkg.py`, `prune.py`, `physx_pkg.py`, `signing.py`, `rust_build.py`, `smoke_check.py`, `build.py`, `release.py`, `vhd_verify.py` и др.) используют только стандартную библиотеку Python (`Pillow` больше не требуется). Для оффлайн-перепаковки витрины `showcase_v12.bin` служит dev-скрипт [`tools/pack_showcase_v12.py`](../tools/pack_showcase_v12.py).
- **Rust (`rustup` / `cargo` / `rustc` MSVC)** — для компиляции Rust-воркспейса [`src/Cargo.toml`](../src/Cargo.toml): общей библиотеки (`src/crates/ofd_core`), нативного установщика (`src/setup_rust`) и многопоточного SFX-распаковщика (`src/sfx_rust`) со статическим CRT (зафиксировано в [`src/.cargo/config.toml`](../src/.cargo/config.toml)).
- **7-Zip** (`C:\Program Files\7-Zip\7z.exe`) — для распаковки официального установщика NVIDIA и упаковки `payload.7z` (`LZMA2:d24`, `-mf=off`, `-mx=4`, `-ms=on`, `-mmt=16`).
- **Windows 10/11 SDK** (`rc.exe`, `makecat.exe` и `signtool.exe`) и **Visual Studio Build Tools** (линковщик MSVC, необходимый для Rust).

> `build.rs` обоих Rust-крейтов автоматически ищет `rc.exe`, а `scripts/build.py` автоматически определяет `7z.exe`, `signtool.exe` и `makecat.exe` (или принимает их через `--seven-zip`, `--signtool`, `--makecat`).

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

1. **Распаковка исходного пакета (`[1/8]`):** Извлекает содержимое официального установщика NVIDIA через `7z.exe` во временный каталог `<work-dir>\driver_unpacked`.
2. **Патчинг INF, Phase Guard и PhysX-манифест (`[2/8]`):**
   - Вызывает [`scripts/inject.py`](../scripts/inject.py): автоопределяет кодировку INF (UTF-16LE / UTF-8 BOM / `latin1`), проверяет целостность `devices.json` и коллизии со стоковым `nv_dispi.inf`, находит `ntamd64`-таблицы через `[Manufacturer]` (с fallback на `[NVIDIA_Devices.NTamd64*]`) и сопоставляет доноров из `templates` (`donor` -> `fallbacks` -> базовый префикс `VEN+DEV`), внедряет 70 Hardware ID, вставляет строки внутрь `[Strings]` и гарантирует `HKR,,RM1457588,%REG_DWORD%,1` для снятия Ошибки 43.
   - Запускает **NVI Phase Guard** и радар `625.xx+` ([`audit_guards.py`](../scripts/audit_guards.py)): проверяет whitelist-ы фаз активных/транслируемых `.nvi`-манифестов (`PhysX.nvi`, `MSVCRT/*.nvi`, `HDAudio.nvi`, `PPC/USBC.nvi` и неперечисленных `.nvi`; удаляемый `DisplayDriver.nvi` не блокирует сборку; для принудительного обхода предусмотрен `--ignore-phase-guard`), а также предупреждает о неизвестных плагинах `Display.NvContainer\plugins` (`prune.known_container_plugins`) и новых верхних каталогах (`prune.known_stripped_top_dirs`).
   - Извлекает точные версии компонентов драйвера/HD Audio/PhysX и парсит `PhysX\PhysX.nvi` в декларативный `PhysX\physx_manifest.json` (обработка в Rust — [`physx_manifest.rs`](../src/setup_rust/src/physx_manifest.rs)).
3. **Сертификат, Win32 Панель управления и чистка `Display.Driver` (`[3/8]`):**
   - Копирует `.cer`-сертификат в `FrankenDriver\FrankenDriver.cer`, извлекает автономные файлы `nvcplui.exe`, `nvcpluir.dll`, `nvImage.dll`, `NvGpuUtilization.exe` и `EULA.txt` из `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle` (через [`nvcpl_pkg.py`](../scripts/nvcpl_pkg.py), с проверкой PE-импортов и `DELAY_IMPORT`, приоритет локалей `root > en-US`) в `Display.NVCPL\` и удаляет исходный Store-пакет.
   - Вызывает `prune_display_driver` ([`scripts/prune.py`](../scripts/prune.py), с поддержкой UTF-16LE / UTF-8 BOM / `latin1` INF): удаляет мёртвые файлы NVI2 (`DisplayDriver.nvi`, `DisplayDriverExt.dll`, `DisplayDriverExt64.dll`), телеметрию (`NvTelemetry64.dll`, `_nvtopps.dll`, `nvtopps.db3`, `nvprofileupdaterplugin.dll`, `_DisplayDriverRAS.dll` и их `.p_`/`.pb_`/`.??_` сжатые версии), ~640 МБ Linux/WSL2 GPU-библиотек (`*.so*`, ELF `nvidia-smi` / `nvidia-ngx-updater`), а также вычищает висячие `CopyINF` и упоминания удалённых файлов из `SourceDisksFiles`/`CopyFiles`/`UserModeDriverNameWsl` во всех остающихся `Display.Driver\*.inf`. Ноутбучные OEM `.inf` удаляются по умолчанию (флаг `--keep-oem-infs` сохраняет их; `--keep-wsl` сохраняет WSL2-библиотеки).
4. **Каталог безопасности (`[4/8]`):** Временно разворачивает сжатые `.dl_` / `.ex_` / `.sy_` (по `[SourceDisksFiles*]`) через системный `expand.exe`, строит `nv_disp.cdf` (`CatalogVersion=2`, `HashAlgorithms=SHA256`) по всем файлам `Display.Driver`, компилирует `nv_disp.cat` через `makecat.exe` и подписывает каталог через [`signing.py`](../scripts/signing.py) (RFC3161 DigiCert/Sectigo/GlobalSign либо чистый SHA256 без TSA при `--offline`; очистка `nv_disp.cdf` гарантирована через `try/finally`).
5. **Кешируемая компиляция Rust `setup.exe`, обрезка и метаданные (`[5/8]`):**
   - Получает `setup.exe` через [`rust_build.py`](../scripts/rust_build.py): использует content-hash кеш `build_cache/engine/<hash>/` (или `--prebuilt-engine`, или принудительную пересборку `--rebuild-engine`) со встроенной V12+ ASCII/Braille витриной [`data/showcase_v12.bin`](../data/showcase_v12.bin), затем подписывает `setup.exe`.
   - Оставляет только рабочие каталоги (`Display.Driver`, `Display.NVCPL`, `HDAudio`, `PhysX`, `MSVCRT`, `PPC`, `FrankenDriver`, `NVProfileInspector`, `Showcase`) и `setup.exe` — полностью вырезает `NVI2`, `NvApp`, `ShadowPlay`, `FrameViewSDK`, `NvContainer` и `NvTelemetry`.
   - Загружает и проверяет по SHA-256 **NVIDIA Profile Inspector v3.0.2.1** (постоянный кеш `./build_cache` / `--cache-dir`) и формирует декларативный `Showcase\package_meta.json` (витрина 17 игр уже запечена внутри `setup.exe`, JPEG-кеш больше не используется).
6. **Pre-pack Smoke Check (`[6/8]`):** Выполняется [`smoke_check.py`](../scripts/smoke_check.py): проверяет `nv_dispi.inf` (`RM1457588=1`), целостность `CopyINF`/`SourceDisksFiles`/`CopyFiles`, висячие ссылки в `AddReg`/`Services`/`RegisterDlls` и `CatalogFile*` во всех `Display.Driver\*.inf`, `HDAudio\*.inf` и `PPC\*.inf`, при наличии WDK прогоняет `infverif.exe` (ищет в SDK рядом с `makecat.exe`), проверяет цифровую подпись `nv_disp.cat` и `setup.exe` (`signtool verify /pa`), структуру и файлы `physx_manifest.json`, `vc_redist`/`Display.NVCPL` из `package_meta.json` и отсутствие запрещённых директорий/`*.nvi`.
7. **SFX-стаб и упаковка (`[7/8]`):** Собирает `src/sfx_rust` в `--release`, дописывает блок метаданных `;!@OFD@!1 ... ;!@OFD_END@!`, упаковывает распакованный пакет в `payload.7z` и объединяет в монолитный `.exe`.
8. **Финальная подпись (`[8/8]`):** Подписывает готовый `OpenFrankenDriver_v2_Beta_<ver>.exe` с меткой времени RFC3161 и верифицирует через `signtool verify /pa`.

---

## 4. Ручная сборка шаг за шагом

> **Внимание:** автоматическая сборка через `python scripts\build.py` предпочтительна, так как формирует `nv_disp.cdf` с уникальными тегами, генерирует `physx_manifest.json`, проводит статические проверки директив INF / WDK `infverif.exe` и собирает `Showcase\package_meta.json` автоматически.

1. **Распакуйте исходный драйвер:**
   ```cmd
   7z x "путь\к\драйверу.exe" -obuild_work -y
   ```
2. **Внедрите HWID мутантов и фикс Ошибки 43 (`RM1457588=1`):**
   ```cmd
   python scripts\inject.py build_work\Display.Driver\nv_dispi.inf
   ```
3. **Извлеките Win32 Панель управления (`Display.NVCPL`):**
   Распакуйте файлы `nvcplui.exe`, `nvcpluir.dll`, `nvImage.dll`, `NvGpuUtilization.exe`, `EULA.txt` (и транзитивные зависимости из архива) из `build_work\Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle` в `build_work\Display.NVCPL\`, затем удалите `build_work\Display.Driver\NVCPL`. Скопируйте `.cer`-сертификат в `build_work\FrankenDriver\FrankenDriver.cer`.
4. **Пересоберите и подпишите `nv_disp.cat`:**
   Временно разверните `.dl_` / `.ex_` / `.sy_` в `build_work\Display.Driver` (`expand.exe`), сгенерируйте `nv_disp.cdf` с секцией `[CatalogHeader]` (`Name=nv_disp.cat`, `CatalogVersion=2`, `HashAlgorithms=SHA256`) и `[CatalogFiles]` (`<HASH>tag=relpath`), выполните сборку и подпись, затем удалите `nv_disp.cdf` и временные файлы:
   ```cmd
   pushd build_work\Display.Driver
   makecat -v nv_disp.cdf
   signtool sign /f ..\..\certs\OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 nv_disp.cat
   popd
   ```
5. **Соберите `setup.exe` и `sfx_stub.exe` на Rust (из общего воркспейса `src\Cargo.toml`):**
   ```cmd
   cargo build --release --manifest-path src\Cargo.toml -p open_franken_setup -p open_franken_sfx
   ```
   Скопируйте `src\target\release\setup.exe` в `build_work\setup.exe` и подпишите его через `signtool`.
6. **Подготовьте `PhysX\physx_manifest.json`, `NVProfileInspector` и `Showcase`:**
   Генерация `physx_manifest.json`, загрузка `NVProfileInspector v3.0.2.1`, обрезка блоат-каталогов (`apply_beta_trim`) и создание `Showcase\package_meta.json` реализованы функциями модулей [`scripts/physx_pkg.py`](../scripts/physx_pkg.py) / [`scripts/build.py`](../scripts/build.py) на базе профиля [`data/build_profile.json`](../data/build_profile.json); оставьте в `build_work` только перечисленные в профиле каталоги и `setup.exe`.
7. **Запакуйте и соберите финальный `.exe`:**
   ```cmd
   7z a payload.7z build_work\* -m0=LZMA2:d24 -mf=off -mx=4 -ms=on -mmt=16
   ```
   Допишите к `src\target\release\sfx_stub.exe` блок `;!@OFD@!1\r\nversion=<ver>\r\ninstall_dir=%SystemDrive%\NVIDIA\OpenFrankenDriver\<ver>\r\n;!@OFD_END@!\r\n`, приклейте `payload.7z` и подпишите итоговый `.exe` через `signtool`.

---

## 5. Релизный пайплайн, документация и headless-проверка VHD

Самый надёжный способ собрать и проверить будущий релиз — запустить [`scripts/release.py`](../scripts/release.py):

```cmd
python scripts\release.py --nvidia-exe C:\drivers\621.40-desktop-win10-win11-64bit-international-dch-whql.exe --output C:\drivers\OpenFrankenDriver_v2_Beta_621.40.exe
```

(По умолчанию `release.py` выполняет сборку `build.run_build` in-process, проверяет архив `7z t` / `7z l -slt` и запускает локальный headless CLI + `--dry-run` smoke через `smoke_check.run_local_headless`, не падая из-за того, что README всё ещё указывает на прошлый публичный релиз. Полезные флаги: `--offline`, `--sync-docs` / `--check-docs`, `--no-headless-smoke`, `--full-verify`, `--full-extract-test`.)

Для локальной и VHD-проверки предусмотрен [`scripts/vhd_verify.py`](../scripts/vhd_verify.py) (вкл. совместимую команду `local-headless`, делегирующую в `smoke_check.run_local_headless`):
- `python scripts\vhd_verify.py local-headless` — локальная headless-проверка `--help`, `--version`, `--validate-package`, `--verify-installed`, `--dry-run`, `--uninstall --dry-run` и валидации неизвестных/конфликтующих флагов без VHD/`diskpart` *(консоль должна быть запущена от имени Администратора из-за `requireAdministrator` в манифестах `.exe`)*;
- `python scripts\vhd_verify.py stage --target win11 --installer <exe>` / `collect` / `rollback` — автоматическая работа с `D:\TestWin.vhd` (`TestWin10.vhd`) через `diskpart` от имени Администратора.

> При переходе на новую крупную ветку драйвера NVIDIA (например `625.xx+`) прогоните `python scripts\build.py --audit-only --nvidia-exe <новый.exe>`, проверьте радар **NVI Phase Guard**, **Container Plugin Guard**, неизвестные верхние каталоги и **NVCPL PE imports** (`--ignore-phase-guard` используйте только осознанно), после чего при необходимости обновите [`data/build_profile.json`](../data/build_profile.json) (включая секцию `cleanup.*` и INF-маркеры без правки Rust-кода) и шаблоны `templates` (`donor`, `fallbacks`) в [`data/devices.json`](../data/devices.json).
