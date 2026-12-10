# Устранение неполадок (Troubleshooting)

Если при установке или эксплуатации OpenFrankenDriver v2 возникли проблемы, ниже собраны проверенные решения и пути к диагностическим логам.

---

## 1. Windows не даёт запустить `.exe` или отклоняет драйвер с Ошибкой 52 (Code 52 / SmartScreen / Secure Boot)

OpenFrankenDriver подписан локальным сертификатом самоподписанного доверия проекта с меткой времени RFC3161 (`signtool verify /pa`), а не коммерческим EV-сертификатом Microsoft.
- **SmartScreen при запуске `.exe`:** нажмите **«Подробнее» (More info)** -> **«Выполнить в любом случае» (Run anyway)**.
- **Testsigning не нужен:** `bcdedit /set testsigning on` не требуется. Во время установки `setup.exe` импортирует `FrankenDriver.cer` в хранилища `Root`, `CA` и `TrustedPublisher`.
- **Ошибка 52 (`Code 52`) при включённом UEFI Secure Boot:** ядро `nvlddmkm.sys` остаётся оригинальным WHQL, но на системах со строгой политикой Code Integrity / корпоративным WDAC при активном **UEFI Secure Boot** (`UEFISecureBootEnabled=1`) Windows может отклонять самоподписанный каталог `nv_disp.cat`. В этом случае установщик автоматически откатит staged-драйвер и явно укажет на активный Secure Boot — если штатная установка в корпоративной/строгой среде заблокирована политикой, отключите Secure Boot в BIOS/UEFI или проверьте доверие сертификата `FrankenDriver.cer` в `Root` и `TrustedPublisher`.

---

## 2. Видеокарта показывает Ошибку 43 (Code 43) в Диспетчере устройств или драйвер перезаписался Windows Update

1. Встроенный ключ `RM1457588=1` обходит базовую проверку VBIOS у поддерживаемых мутантов, но при обновлении поверх официальной сборки в системе остаются хвосты реестра, а стандартный Windows Update может в фоне заменить наш модифицированный драйвер на стоковый WHQL.
2. По умолчанию в установщике включена опция **«Запретить перезапись через Windows Update»** (`ExcludeWUDriversInQualityUpdate=1`, `SearchOrderConfig=0`) — перед включением сохраняются исходные значения политик Windows Update; при обновлении на более новую версию OpenFrankenDriver установка продолжает работать штатно. Если при повторной установке снять эту галочку (или передать `--allow-wu-drivers` / `--no-wu-block`), а также при удалении через `uninstaller.exe`, исходная политика Windows Update автоматически восстанавливается.
3. Если Error 43 уже появилась: перезагрузитесь в **Безопасный режим Windows**, удалите видеодрайвер через **DDU**, затем запустите OpenFrankenDriver v2 с отметкой **«Чистая установка»** (или ключ `--clean`). Если видеодрайвер уже активен (`Problem=0`), а отложенный код `3010` вернул только драйвер HD Audio, принудительный ребут не требуется (звук применится при следующем штатном перезапуске); если же перезагрузка потребовалась самому видеодрайверу, кнопка **«Перезагрузить сейчас»** инициирует системный рестарт с записью кода ошибки в `setup.log` при блокировке политиками ОС.
4. Если вашей карты ещё нет в базе, откройте [Issue](https://github.com/lnp/OpenFrankenDriver/issues), приложите точный Hardware ID из Диспетчера устройств и скриншот GPU-Z — полный список текущих конфигураций находится в [SUPPORTED_DEVICES.md](SUPPORTED_DEVICES.md).
5. **Если вы настраиваете карту на Linux / Ubuntu (включая 26.10+):** отдельный драйвер не требуется — см. раздел [Работа на Linux](../README.md#linux) (`modprobe` с `RM1457588=1;` + обновление `initramfs` до перезагрузки).

---

## 3. Классическая Панель управления NVIDIA (`nvcplui.exe`) не открывается или не отображается

1. Убедитесь, что в компонентах при установке была выбрана **Классическая Панель управления (nvcplui.exe)** и на месте файл `C:\Program Files\NVIDIA Corporation\Control Panel Client\nvcplui.exe`.
2. Проверьте, запущена ли системная служба **`NVDisplay.ContainerLocalSystem`** (`services.msc` -> NVIDIA Display Container LS). Если служба остановлена, запустите её.
3. Если ранее стояла Microsoft Store-версия Панели управления NVIDIA, конфликтующий AppX может мешать запуску Win32-версии. При установке Win32 Панели управления установщик автоматически удаляет конфликтующий Store AppX и прописывает `App Paths` / `EnableNvcplUIOnDCH` (если ранее стоял проблемный стоковый драйвер, дополнительно отметьте **«Чистая установка»**).

---

## 4. Игры вылетают или падают на античите

Модуль ядра `nvlddmkm.sys` в OpenFrankenDriver **не патчен** и сохраняет оригинальную заводскую подпись Microsoft/NVIDIA WHQL. Если античит ругается:
- Убедитесь, что в вашей системе **не включён** тестовый режим (`bcdedit` -> строка `testsigning` должна отсутствовать или иметь значение `No`).
- Если ранее вы использовали сторонние репаки с вырезанным ядром или включённым `testsigning`, выключите его от имени Администратора:
  ```cmd
  bcdedit /set testsigning off
  ```
  и перезагрузите ПК.

---

## 5. Где смотреть логи установки

Установщик `setup.exe` пишет подробный лог всех операций с точными кодами возврата `pnputil`, нативного `crypt32` (`CertOpenStore`), реестра и SetupAPI:

- Основной путь: **`%ProgramData%\OpenFrankenDriver\setup.log`** (обычно `C:\ProgramData\OpenFrankenDriver\setup.log`)
- Резервный путь (если нет доступа к `%ProgramData%`): **`%TEMP%\OpenFrankenDriver_setup.log`**

При обращении в Issues обязательно прикладывайте содержимое `setup.log` (кнопкой **`Копировать лог`** прямо из шапки установщика или из файла) и скриншот окна Диспетчера устройств (вкладка «События» / «Состояние устройства»).

Также доступны автономные headless-проверки через готовый `OpenFrankenDriver_v2_<ver>.exe` или распакованный `setup.exe` *(запускайте из консоли от имени Администратора — в манифесте задан `requireAdministrator`)*:
- `OpenFrankenDriver_v2_<ver>.exe --verify` — проверка оверлея, TOC и CRC32 всех сжатых чанков `OFB1` в памяти без записи на диск;
- `OpenFrankenDriver_v2_<ver>.exe --dry-run [--silent|--clean]` и `--uninstall --dry-run` — сухая симуляция пайплайна без изменений в системе;
- `setup.exe --verify-installed --report-json check.json` — проверка активного devnode GPU, `NGXCore`, службы `NVDisplay.ContainerLocalSystem`, `nvcplui.exe`, `PhysX` и записи ARP;
- `--validate-package` (на монолитном `.exe` или с `--package-dir <path>` на `setup.exe`, также поддерживает `--report-json`) — проверка целостности пакета без запуска установки.

> В `setup.log` также пишется строка `[UNPACK] timings: threads=... boot=...ms core=...ms total=...ms skipped_physx=... skipped_vcpp=...` с точным временем распаковки.

---

## 6. Как полностью удалить драйвер

- **Штатное удаление через Windows:** **Параметры -> Приложения -> Установленные приложения -> OpenFrankenDriver -> Удалить** (запустит `C:\Program Files\OpenFrankenDriver\uninstaller.exe --uninstall`, который корректно удалит OEM INF, `PhysX`, `HDAudio`, `Display.NVCPL`, ярлыки и реестр).
- **Тихое удаление из командной строки (от имени Администратора):**
  ```cmd
  "C:\Program Files\OpenFrankenDriver\uninstaller.exe" --uninstall --silent
  ```
- **Аварийная чистка:** Используйте **Display Driver Uninstaller (DDU)** в Безопасном режиме Windows.
