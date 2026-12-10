# Реверс-инжиниринг официального установщика NVIDIA (`NVI2`) и архитектура v2

Этот документ фиксирует результаты статического и бинарного анализа официального установщика NVIDIA (`NVI2.DLL` / `NVI2UI.DLL` / `.nvi`-манифесты), на основе которых была спроектирована нативная замена **OpenFrankenDriver v2** на Rust + Windows SetupAPI.

---

## 1. Устройство и узкие места официального `NVI2`

Исследование бинарников `NVI2.DLL` и `NVI2UI.DLL` (32-битный x86 COM-движок из стандартной поставки NVIDIA) показало следующие архитектурные особенности:

1. **Однопоточный разбор 43 INF до начала установки (`> 50 МБ`):**
   Официальный `setup.exe` до показа экрана установки или старта PnP разбирает весь комплект драйверных `.inf` (включая десятки ноутбучных и OEM-профилей вроде `nvlti.inf` размером 14.8 МБ) через однопоточный COM-движок.
2. **Кэш `Installer2` и дублирование шагов:**
   Во время подготовки и после распаковки движок разворачивает внутренний кэш в `C:\Program Files\NVIDIA Corporation\Installer2`, пересчитывает граф `.nvi`-манифестов подпакетов и выполняет последовательные COM-фазы, что выливается в 1.5–3 минуты простоя на «Подготовке к установке» и ~4–5 минут общего времени установки.
3. **Устаревший UI-движок на встроенном Internet Explorer (`MSHTML`):**
   Дизассемблирование `NVI2UI.DLL` (`machine=0x014c`, x86) и `0000.ui.forms` подтверждает использование ActiveX-контейнера `AtlAxWin140` (`CAxHostWindow`), `CLSID_WebBrowser` (`{8856F961-340A-11D0-A96B-00C04FD705A2}`), `CHtmlHostServices` и HTML-презентации со встроенным `iframe` на внешний `https://gfwsl.geforce.com/...`. При недоступности сети или урезанном движке MSHTML движок опирается на устаревшую инфраструктуру IE.
4. **Навязанный стек `NVIDIA App` и телеметрии:**
   Штатная поставка тащит `Display.NvApp` со встроенным Chromium (`libcef.dll`), набором контейнеров `NvContainer.*` и фоновыми службами телеметрии (`NvTelemetry`, плагин `_nvtopps`).

> В OpenFrankenDriver v2 весь стек `NVI2` полностью удалён. Выбор целевого INF выполняется за миллисекунды с ранжированием специфичности PCI Hardware ID (`gpu::select_display_inf_with_contracts`), а установка выполняется напрямую через `pnputil.exe` и Win32 SetupAPI примерно за 1.5 минуты вместе с распаковкой.

---

## 2. Матрица замены механизмов `NVI2` в `src/setup_rust`

При переходе с `.nvi`-манифестов на собственный Rust-установщик был выполнен аудит фаз официальных `.nvi`, а для новых версий драйверов предусмотрены: прямая валидация всех элементов исполняемого `PhysX\PhysX.nvi` в `physx_pkg.py` (с опциональным обходом `--ignore-phase-guard`) и **NVI Phase Guard** в `scripts/audit_guards.py` (`--audit-only`), сигнализирующий о неожиданных `.nvi`-манифестах, новых плагинах контейнера и новых корневых папках.

| Фаза / действие в официальном `.nvi` | Реализация в OpenFrankenDriver v2 (`src/setup_rust`) |
| --- | --- |
| `<file>` и `<addReg>` в `DisplayDriver.nvi` | Выполняются нативно Windows PnP / `pnputil /add-driver <selected_inf> /install` (с откатом через `DriverStore\FileRepository` при апгрейде или `/export-driver` при замене чужого/старого пакета; при `--clean` старые OEM сносятся до установки, а `[AddReg]` нового драйвера сохраняются) |
| `CheckIfNvCplUIPresent` / удаление Win32 NVCPL через `nvxdapix` | Фиксация `EnableNvcplUIOnDCH=1` в `NVTweak` и completed-триггеров `nvlddmkm\Parameters\Global\Startup\RemoveControlPanelClient* = 1`, удаление конфликтующего Store AppX и деплой `Display.NVCPL` строго в финале |
| `_nvtopps` / `_NvGSTPlugin` в `NVDisplayContainer` | Удаление `_NvGSTPlugin.dll` и телеметрийных плагинов на этапе сборки + преконфигурация `DisableLoad=1` для известных плагинов телеметрии до запуска контейнера |
| `NGXUpdater` (`nvngx_update.exe -forced_update`) | Прямой запуск процесса для выбранного DriverStore INF с таймаутом 1 с (без зависания без интернета) |
| `checkDriverInterruptModeIssue` | Нативная проверка и принудительное включение режима прерываний MSI в реестре устройства (`check_and_fix_msi_interrupt_mode`) |
| `CheckDanglingDeviceRemoval` | SetupAPI-очистка зависших виртуальных корневых устройств `ROOT\NVMODULETRACKER` и `ROOT\NVVHCI` |
| `Confirm-install` | Опрос SetupAPI devnode (`CM_Get_DevNode_Status` строго по PCI Display GPU с проверкой `CR_SUCCESS`) с обязательной диагностикой Code 43 / Code 52 (+ UEFI Secure Boot) и откатом к резервному OEM INF при сбое |
| `HDAudio.nvi` | Прямая установка `HDAudio\*.inf` (`meta.hdaudio_infs`, напр. `nvhda.inf`) через `pnputil /add-driver` (таймаут 60 с; при `3010` на занятом аудиоустройстве активация откладывается до следующего рестарта без принудительной перезагрузки GPU) |
| `PhysX.nvi` + legacy MSI | Декларативная генерация `PhysX\physx_manifest.json` на этапе сборки и нативное развёртывание файлов, безопасное обновление `PATH` и ключей реестра x86/x64 (allowlist `safe_physx_reg_root` при установке и удалении) с буферизованным удалением старых MSI |

---

## 3. Порядок шагов при сборке и запуске v2

1. `scripts/build.py` селективно (`7z x -i!`) извлекает нужные папки, применяет патч `nv_dispi.inf`, чистит `CopyINF`/`AddSoftware` и телеметрию по всем `Display.Driver/*.inf`, запускает **Phase Guard**, строит `physx_manifest.json`, пересобирает и подписывает `nv_disp.cat`, компилирует `src/setup_rust`, кладёт подписанный `uninstaller.exe` в `Group 1 Core` (в `Group 0 Bootstrap` — только `Showcase\package_meta.json`), удаляет `NVI2` и блоат-пакеты и однопроходно упаковывает всё в единый подписанный `.exe` с `OFB1` (`Brotli q=7`, чанки `32 MiB`, `lgwin=24`) оверлеем.
2. При запуске единый `setup.exe` удерживает `Local\OpenFrankenDriver_SetupMutex`, за `< 50 мс` распаковывает bootstrap в `%SystemDrive%\NVIDIA\OpenFrankenDriver\<ver>` с маркером `.ofd_sfx_unpack` и сразу открывает GUI (параллельно дораспаковывая `Group 1..3` на лету).
3. Все действия установщика протоколируются в `%ProgramData%\OpenFrankenDriver\setup.log` (резервный — `%TEMP%\OpenFrankenDriver_setup.log`).
