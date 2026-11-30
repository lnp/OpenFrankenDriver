# Инструкция по самостоятельной сборке (v2)

OpenFrankenDriver v2 позволяет взять любой чистый официальный пакет драйверов NVIDIA DCH WHQL с [nvidia.com](https://www.nvidia.com/drivers) и собрать из открытых исходников автономный подписанный инсталлятор на базе **Rust + Win32 SetupAPI** без `NVI2`, `NVIDIA App` и телеметрии.

---

## 1. Необходимые зависимости (Windows x64)

- **Python 3.10+** и библиотека **`Pillow`** (опционально для автообрезки обложек витрины игр; все остальные модули скриптов сборки — стандартная библиотека Python):
  ```cmd
  pip install Pillow
  ```
- **Rust (`rustup` / `cargo` / `rustc` MSVC)** — для компиляции нативного установщика (`src/setup_rust`) и многопоточного SFX-распаковщика (`src/sfx_rust`) со статическим CRT (`-C target-feature=+crt-static`).
- **7-Zip** (`C:\Program Files\7-Zip\7z.exe`) — для распаковки официального установщика NVIDIA и упаковки `payload.7z` (`LZMA2:d24`, `-mf=off`, `-mx=4`, `-ms=on`).
- **Windows 10/11 SDK** (`makecat.exe` и `signtool.exe`) и **Visual Studio Build Tools** (линковщик MSVC, необходимый для Rust).

> Все пути к утилитам `7z.exe`, `signtool.exe` и `makecat.exe` скрипт определяет автоматически (или принимает через `--seven-zip`, `--signtool`, `--makecat`).

---

## 2. Подготовка сертификата подписи

Если собственный сертификат ещё не создан, `scripts/build.py` автоматически сгенерирует пару `certs/OpenFrankenDriver.pfx` и `certs/OpenFrankenDriver.cer` с помощью [create_cert.ps1](../scripts/create_cert.ps1) (пароль по умолчанию: `1234`, изменяется через `--pfx-pass`).

Для ручного перевыпуска сертификата:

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

1. **Распаковка исходного пакета (`[1/8]`):** Извлекает содержимое официального установщика NVIDIA через `7z.exe` во временный каталог `build_temp\driver_unpacked`.
2. **Патчинг INF, Phase Guard и PhysX-манифест (`[2/8]`):**
   - Вызывает [`scripts/inject.py`](../scripts/inject.py): автоопределяет кодировку INF (UTF-16LE / `latin1`), удаляет ссылки на ноутбучный контроллер `nvpcf.inf`, динамически находит все таблицы `[NVIDIA_Devices.NTamd64.10.0...*]` (с резервными донорами `FALLBACK_DONORS`), внедряет 70+ Hardware ID из [`data/devices.json`](../data/devices.json) и прописывает `HKR,,RM1457588,%REG_DWORD%,1` для снятия Ошибки 43.
   - Запускает **NVI Phase Guard** ([`beta_builder.py`](../scripts/beta_builder.py)): проверяет `.nvi`-манифесты официального пакета на появление новых неизвестных фаз (если NVIDIA добавит новую фазу в будущем драйвере, сборка остановится до аудита; для принудительной сборки предусмотрен флаг `--ignore-phase-guard`).
   - Извлекает точные версии компонентов драйвера/HD Audio/PhysX и парсит `PhysX\PhysX.nvi` в декларативный [`physx_manifest.json`](../src/setup_rust/src/physx_manifest.rs) (реестр x86/x64 без MSI-инсталлятора).
3. **Сертификат, Win32 Панель управления и чистка `Display.Driver` (`[3/8]`):**
   - Копирует `FrankenDriver.cer` в `FrankenDriver\`, извлекает автономные файлы `nvcplui.exe`, `nvcpluir.dll`, `nvImage.dll`, `NvGpuUtilization.exe` и `EULA.txt` из `Display.Driver\NVCPL\*.appx` в `Display.NVCPL\` и удаляет исходный Store AppX.
   - Вызывает `prune_display_driver` (с поддержкой UTF-16LE и `latin1` INF): удаляет мёртвые файлы NVI2 (`DisplayDriver.nvi`, `DisplayDriverExt.dll`), телеметрию (`NvTelemetry64.dll`, `_nvtopps.dll`, `nvtopps.db3`, `nvprofileupdaterplugin.dll`, `_DisplayDriverRAS.dll`) и ~610 МБ Linux/WSL2 GPU-библиотек (`*.so*`, ELF `nvidia-smi` / `nvidia-ngx-updater`), вычищая их упоминания из `SourceDisksFiles`/`CopyFiles`/`UserModeDriverNameWsl` во всех оставшихся `.inf`. Флаг `--keep-wsl` сохраняет WSL2-библиотеки; `--desktop-only` удаляет 42 ноутбучных OEM `.inf` (~52.7 МБ).
4. **Каталог безопасности (`[4/8]`):** Временно разворачивает сжатые `.dl_` / `.ex_` / `.sy_` файлы через системный `expand`, строит `nv_disp.cdf` (`CatalogVersion=2`, `HashAlgorithms=SHA256`) по всем файлам `Display.Driver`, компилирует `nv_disp.cat` через `makecat.exe` и подписывает каталог через `signtool.exe` с меткой времени RFC3161 DigiCert (`http://timestamp.digicert.com`, очистка `nv_disp.cdf` и временных копий гарантирована через `try/finally`).
5. **Компиляция Rust `setup.exe`, обрезка блоат-компонентов и витрина (`[5/8]`):**
   - Собирает `src/setup_rust` в `--release` со статическим CRT и подписывает `setup.exe` тем же сертификатом.
   - Оставляет только рабочие каталоги (`Display.Driver`, `Display.NVCPL`, `HDAudio`, `PhysX`, `MSVCRT`, `PPC`, `FrankenDriver`, `NVProfileInspector`, `Showcase`) и `setup.exe` — полностью вырезает `NVI2`, `NvApp`, `ShadowPlay`, `FrameViewSDK`, `NvContainer` и `NvTelemetry`.
   - Загружает и проверяет по SHA-256 **NVIDIA Profile Inspector v3.0.2.1** (`NVProfileInspector\`), формирует `Showcase\package_meta.json` и двуязычную витрину игр из [`data/games_showcase.json`](../data/games_showcase.json) (при наличии сети скачивает обложки в локальный кеш `%TEMP%\OpenFrankenDriver_cache`).
6. **Pre-pack Smoke Check (`[6/8]`):** Проверяет наличие модификаций `nv_dispi.inf`, существование всех файлов из `SourceDisksFiles`/`CopyFiles`, корректность `CatalogFile` у каждого `.inf` в `Display.Driver\`, валидность цифровой подписи `nv_disp.cat` и `setup.exe` (`signtool verify /pa`), структуру `physx_manifest.json`, целостность обложек витрины и отсутствие запрещённых директорий (`NVI2`, `NvApp`, `NvTelemetry`, `ShadowPlay`, `FrameViewSDK`).
7. **SFX-стаб и упаковка (`[7/8]`):** Собирает `src/sfx_rust` в `--release`, дописывает блок метаданных `;!@OFD@!1 ... ;!@OFD_END@!`, упаковывает распакованный пакет в `payload.7z` и объединяет в монолитный `.exe`.
8. **Финальная подпись (`[8/8]`):** Подписывает готовый `OpenFrankenDriver_v2_Beta_<ver>.exe` с меткой времени RFC3161 и верифицирует через `signtool verify /pa`.

### Дополнительные ключи `build.py`

| Ключ | Назначение |
| --- | --- |
| `--nvidia-exe <path>` | Путь к исходному `.exe` драйвера NVIDIA |
| `--output <path>` | Итоговый путь для собранного `.exe` |
| `--work-dir <dir>` | Рабочая временная папка (по умолчанию `build_temp`) |
| `--pfx <path>` / `--pfx-pass <pass>` | Пользовательский `.pfx` сертификат и пароль |
| `--seven-zip`, `--signtool`, `--makecat` | Явные пути к утилитам |
| `--ignore-phase-guard` | Продолжить сборку, если Phase Guard нашёл новую фазу `.nvi` |
| `--keep-wsl` | Сохранить ~610 МБ Linux/WSL2 GPU-библиотек (по умолчанию вырезаются) |
| `--desktop-only` | Удалить 42 ноутбучных OEM `.inf` (~52.7 МБ), оставив только `nv_dispi.inf` |

---

## 4. Ручная сборка шаг за шагом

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
   Предварительно распакуйте `.dl_` / `.ex_` / `.sy_` в `Display.Driver` (`expand`) перед хешированием, сформируйте `nv_disp.cdf`, выполните `makecat -v nv_disp.cdf`, удалите временные распакованные копии и подпишите каталог:
   ```cmd
   signtool sign /f certs\OpenFrankenDriver.pfx /p 1234 /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 build_work\Display.Driver\nv_disp.cat
   ```
5. **Соберите `setup.exe` и `sfx_stub.exe` на Rust:**
   ```cmd
   set RUSTFLAGS=-C target-feature=+crt-static
   cargo build --release --manifest-path src\setup_rust\Cargo.toml
   cargo build --release --manifest-path src\sfx_rust\Cargo.toml
   ```
   Скопируйте `src\setup_rust\target\release\setup.exe` в `build_work\setup.exe` и подпишите его через `signtool`.
6. **Подготовьте `PhysX\physx_manifest.json`, `Showcase` и метаданные:**
   Подробная структура `physx_manifest.json`, `Showcase\package_meta.json` и `Showcase\showcase.json` реализована в [`scripts/beta_builder.py`](../scripts/beta_builder.py); оставьте в `build_work` только каталоги `Display.Driver`, `Display.NVCPL`, `HDAudio`, `PhysX`, `MSVCRT`, `PPC`, `FrankenDriver`, `NVProfileInspector`, `Showcase` и исполняемый `setup.exe`.
7. **Запакуйте и соберите финальный `.exe`:**
   ```cmd
   7z a payload.7z build_work\* -m0=LZMA2:d24 -mf=off -mx=4 -ms=on -mmt=16
   ```
   Допишите к `sfx_stub.exe` блок `;!@OFD@!1\r\nversion=<ver>\r\ninstall_dir=%SystemDrive%\NVIDIA\OpenFrankenDriver\<ver>\r\n;!@OFD_END@!\r\n`, приклейте `payload.7z` и подпишите итоговый `.exe` через `signtool`.

---

## 5. Проверка модулей и релизного `.exe` перед публикацией

Перед отправкой изменений и публикацией нового релиза обязательно проверьте оба Rust-крейта, Python-скрипты, подпись и реальную распаковку собранного инсталлятора:

```cmd
cargo test --manifest-path src\setup_rust\Cargo.toml
cargo test --manifest-path src\sfx_rust\Cargo.toml
python -m py_compile scripts\build.py scripts\beta_builder.py scripts\inject.py
signtool verify /pa OpenFrankenDriver_v2_Beta_<ver>.exe
cargo test --manifest-path src\sfx_rust\Cargo.toml tests::verify_real_monolithic_exe_extracts -- --ignored
```

> При переходе на новую крупную ветку драйвера NVIDIA проверьте вывод **NVI Phase Guard** (не пропуская новые фазы `--ignore-phase-guard` без разбора) и при необходимости обновите `FALLBACK_DONORS` в [`scripts/inject.py`](../scripts/inject.py) и `data/devices.json`.
