# Инструкция по самостоятельной сборке (v2)

OpenFrankenDriver v2 позволяет взять любой чистый официальный пакет драйверов NVIDIA DCH WHQL с [nvidia.com](https://www.nvidia.com/drivers) и собрать из открытых исходников автономный подписанный инсталлятор на базе **Rust + Win32 SetupAPI** без `NVI2`, `NVIDIA App` и телеметрии.

---

## 1. Необходимые зависимости (Windows x64)

- **Python 3.10+** и библиотека **`Pillow`** (обязательна для конвертации и обрезки обложек витрины игр; все остальные модули скриптов сборки — стандартная библиотека Python):
  ```cmd
  pip install Pillow
  ```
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
   - Вызывает [`scripts/inject.py`](../scripts/inject.py): автоопределяет кодировку INF (UTF-16LE / UTF-8 BOM / `latin1`), проверяет целостность `devices.json` и коллизии со стоковым `nv_dispi.inf`, удаляет cross-INF `CopyINF` (`nvpcf.inf`, `nvppc.inf`), находит `ntamd64`-таблицы через `[Manufacturer]` (с fallback на `[NVIDIA_Devices.NTamd64*]`) и сопоставляет доноров из `templates` (`donor` -> `fallbacks` -> базовый префикс `VEN+DEV`; статические `fallback_sections` по умолчанию заблокированы и разрешаются только флагом `--allow-fallback-sections` / `--ignore-phase-guard`), внедряет 70 Hardware ID, вставляет строки внутрь `[Strings]` и прописывает `HKR,,RM1457588,%REG_DWORD%,1` для снятия Ошибки 43.
   - Запускает **NVI Phase Guard** ([`audit_guards.py`](../scripts/audit_guards.py)) и **Container Plugin Guard**: проверяет `.nvi`-манифесты во всех оставляемых каталогах и плагины `Display.NvContainer\plugins` (при неизвестных элементах сборка останавливается; для принудительной сборки предусмотрен `--ignore-phase-guard`).
   - Извлекает точные версии компонентов драйвера/HD Audio/PhysX и парсит `PhysX\PhysX.nvi` в декларативный `PhysX\physx_manifest.json` (обработка в Rust — [`physx_manifest.rs`](../src/setup_rust/src/physx_manifest.rs)).
3. **Сертификат, Win32 Панель управления и чистка `Display.Driver` (`[3/8]`):**
   - Копирует `.cer`-сертификат в `FrankenDriver\FrankenDriver.cer`, извлекает автономные файлы `nvcplui.exe`, `nvcpluir.dll`, `nvImage.dll`, `NvGpuUtilization.exe` и `EULA.txt` из `Display.Driver\NVCPL\*.appx|*.msix|*.msixbundle|*.appxbundle` (через [`nvcpl_pkg.py`](../scripts/nvcpl_pkg.py), с проверкой PE-импортов DLL) в `Display.NVCPL\` и удаляет исходный Store-пакет.
   - Вызывает `prune_display_driver` (с поддержкой UTF-16LE / UTF-8 BOM / `latin1` INF): удаляет мёртвые файлы NVI2 (`DisplayDriver.nvi`, `DisplayDriverExt.dll`, `DisplayDriverExt64.dll`), телеметрию (`NvTelemetry64.dll`, `_nvtopps.dll`, `nvtopps.db3`, `nvprofileupdaterplugin.dll`, `_DisplayDriverRAS.dll` и их сжатые `.??_` версии), ~640 МБ Linux/WSL2 GPU-библиотек (`*.so*`, ELF `nvidia-smi` / `nvidia-ngx-updater`), а также вычищает висячие `CopyINF` (`nvpcf.inf`, `nvppc.inf`) и упоминания удалённых файлов из `SourceDisksFiles`/`CopyFiles`/`UserModeDriverNameWsl` во всех остающихся `Display.Driver\*.inf`. Флаг `--keep-wsl` сохраняет WSL2-библиотеки; `--desktop-only` удаляет ноутбучные OEM `.inf`.
4. **Каталог безопасности (`[4/8]`):** Временно разворачивает сжатые `.dl_` / `.ex_` / `.sy_` (по `[SourceDisksFiles*]`) через системный `expand.exe`, строит `nv_disp.cdf` (`CatalogVersion=2`, `HashAlgorithms=SHA256`) по всем файлам `Display.Driver`, компилирует `nv_disp.cat` через `makecat.exe` и подписывает каталог через `signtool.exe` с меткой времени RFC3161 (DigiCert с fallback на Sectigo / GlobalSign; очистка `nv_disp.cdf` и временных копий гарантирована через `try/finally`).
5. **Компиляция Rust `setup.exe`, обрезка блоат-компонентов и витрина (`[5/8]`):**
   - Собирает `src/setup_rust` в `--release` со статическим CRT и подписывает `setup.exe` тем же сертификатом.
   - Оставляет только рабочие каталоги (`Display.Driver`, `Display.NVCPL`, `HDAudio`, `PhysX`, `MSVCRT`, `PPC`, `FrankenDriver`, `NVProfileInspector`, `Showcase`) и `setup.exe` — полностью вырезает `NVI2`, `NvApp`, `ShadowPlay`, `FrameViewSDK`, `NvContainer` и `NvTelemetry`.
   - Загружает и проверяет по SHA-256 **NVIDIA Profile Inspector v3.0.2.1** (постоянный кеш `./build_cache` / `--cache-dir`, с автомиграцией из `%TEMP%\OpenFrankenDriver_cache` -> `NVProfileInspector\`), формирует `Showcase\package_meta.json` и двуязычную витрину 17 игр из [`data/games_showcase.json`](../data/games_showcase.json) (кеш обработанных JPEG-обложек сохраняется в `<cache-dir>\showcase` для ускорения повторных и офлайн-сборок).
6. **Pre-pack Smoke Check (`[6/8]`):** Проверяет наличие модификаций `nv_dispi.inf`, отсутствие проблем с `CopyINF`/`SourceDisksFiles`/`CopyFiles` и наличие `CatalogFile*` во всех `Display.Driver\*.inf`, а также все обнаруженные `HDAudio\*.inf` и (при наличии `PPC\`) `PPC\*.inf`; проверяет цифровую подпись `nv_disp.cat` и `setup.exe` (`signtool verify /pa`), PE-импорты `Display.NVCPL`, структуру `physx_manifest.json`, целостность обложек витрины и отсутствие запрещённых директорий (`NVI2`, `NvApp`, `NvTelemetry`, `ShadowPlay`, `FrameViewSDK`, `DisplayDriverExt*.dll`).
7. **SFX-стаб и упаковка (`[7/8]`):** Собирает `src/sfx_rust` в `--release`, дописывает блок метаданных `;!@OFD@!1 ... ;!@OFD_END@!`, упаковывает распакованный пакет в `payload.7z` и объединяет в монолитный `.exe`.
8. **Финальная подпись (`[8/8]`):** Подписывает готовый `OpenFrankenDriver_v2_Beta_<ver>.exe` с меткой времени RFC3161 и верифицирует через `signtool verify /pa`.

---

## 4. Ручная сборка шаг за шагом

> **Внимание:** автоматическая сборка через `python scripts\build.py` предпочтительна, так как формирует `nv_disp.cdf` с уникальными тегами, генерирует `physx_manifest.json` и кеширует обложки витрины автоматически.

1. **Распакуйте исходный драйвер:**
   ```cmd
   7z x "путь\к\драйверу.exe" -obuild_work -y
   ```
2. **Внедрите HWID мутантов и фикс Ошибки 43 (`RM1457588=1`):**
   ```cmd
   python scripts\inject.py build_work\Display.Driver\nv_dispi.inf
   ```
3. **Извлеките Win32 Панель управления (`Display.NVCPL`):**
   Распакуйте файлы `nvcplui.exe`, `nvcpluir.dll`, `nvImage.dll`, `NvGpuUtilization.exe`, `EULA.txt` из `build_work\Display.Driver\NVCPL\*.appx` в `build_work\Display.NVCPL\`, затем удалите `build_work\Display.Driver\NVCPL`. Скопируйте `.cer`-сертификат в `build_work\FrankenDriver\FrankenDriver.cer`.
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
   Генерация `physx_manifest.json`, загрузка `NVProfileInspector v3.0.2.1`, обрезка блоат-каталогов (`apply_beta_trim`) и создание `Showcase\package_meta.json` + `showcase.json` реализованы функциями модуля [`scripts/beta_builder.py`](../scripts/beta_builder.py) на базе профиля [`data/build_profile.json`](../data/build_profile.json); оставьте в `build_work` только перечисленные в профиле каталоги и `setup.exe`.
7. **Запакуйте и соберите финальный `.exe`:**
   ```cmd
   7z a payload.7z build_work\* -m0=LZMA2:d24 -mf=off -mx=4 -ms=on -mmt=16
   ```
   Допишите к `src\target\release\sfx_stub.exe` блок `;!@OFD@!1\r\nversion=<ver>\r\ninstall_dir=%SystemDrive%\NVIDIA\OpenFrankenDriver\<ver>\r\n;!@OFD_END@!\r\n`, приклейте `payload.7z` и подпишите итоговый `.exe` через `signtool`.

---

## 5. Релизный пайплайн одной командой и ручная проверка перед публикацией

Самый надёжный способ собрать, пересинхронизировать документацию и проверить будущий релиз (включая обновления до новых веток драйвера NVIDIA) — запустить [`scripts/release.py`](../scripts/release.py):

```cmd
python scripts\release.py --nvidia-exe C:\drivers\621.40-desktop-win10-win11-64bit-international-dch-whql.exe --output C:\drivers\OpenFrankenDriver_v2_Beta_621.40.exe
```

(Для оффлайн-сборки из локального `build_cache/` добавьте `--offline`.)

Скрипт последовательно выполняет и верифицирует:
1. `cargo test --manifest-path src\Cargo.toml --workspace`
2. `py_compile` для всех модулей в `scripts\` и `python -m unittest discover -s tests -v`
3. Полную сборку через `scripts\build.py --sync-docs` (включая **NVI Phase Guard**, **Container Plugin Guard**, проверку импортов PE для `Display.NVCPL`, пересчёт `component_sizes_mb` и публикацию декларативных контрактов в `Showcase\package_meta.json`)
4. `python scripts\sync_release_docs.py --check --exe <out_exe>`
5. `signtool verify /pa <out_exe>` и распаковку реального монолита (`verify_real_monolithic_exe_extracts -- --ignored`)
6. Запись итогового манифеста `<output>.release.json` (версия, `size_bytes`, `sha256`, версии компонентов, счётчик GPU).

> При переходе на новую крупную ветку драйвера NVIDIA сначала прогоните `python scripts\build.py --audit-only --nvidia-exe <новый.exe>`, проверьте вывод **NVI Phase Guard**, **Container Plugin Guard** и новых верхних каталогов (`--ignore-phase-guard` используйте только осознанно), после чего при необходимости обновите [`data/build_profile.json`](../data/build_profile.json) и шаблоны `templates` (`donor`, `fallbacks`, `fallback_sections`) в [`data/devices.json`](../data/devices.json).
