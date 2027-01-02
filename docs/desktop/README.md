# Реестр сценариев переноса

## Как проверить оба режима

`just build` собирает `herdr-app` и движок, `just build-desktop` добавляет
программу обновления. По умолчанию открывается Kit. В настройках можно
выбрать классику со следующего запуска. Ключи `--native` и `--classic`
задают режим одного запуска. Когда открыты оба окна, укажите режим перед
командой `status`. Моды Kit хранят настройки в `kit-shared.json`. При первом
запуске исходные значения берутся из `shared.json`.

На Linux проверьте переключение в изолированном Xvfb. Передайте путь к
приложению, каталог с исполняемым файлом hc и новый каталог для снимков.

```sh
bash scripts/test-desktop-modes "$APP" "$HC_DIR" .evidence/modes
bash scripts/test-desktop-network "$APP" "$HC_DIR"
bash scripts/test-native-terminal --desktop
```

Для проверки сети нужны `strace`, `bwrap`, Xvfb, xauth, jq и Python 3.
Если `strace` установлен вне PATH, задайте абсолютный путь в `STRACE`.
Скрипт оставляет включёнными проверки обновлений и фоновые запросы.
В изолированной сети он отслеживает `connect`, `sendto` и `sendmsg`
приложения и его дочерних процессов до ответа `status` и ещё 9 секунд.
Тест требует локального соединения, журнала и сокета движка. Попытка
обратиться по IPv4 или IPv6 за это время приводит к ошибке.

На Linux выполните `just check-desktop` в отдельном тестовом окружении.
Команда собирает тестовый процесс `stand-in` и проверяет окно, движок и
обмен сообщениями без учётных записей. Для проверки одного сценария после
сборки можно выполнить `cargo test --locked -p desk --test window -- pair::`.
Для реального окна используйте отдельный дисплей, временный домашний каталог
и отдельные `HERDR_APP_HOME`, `HERDR_NATIVE_HOME` и `HC_SESSION`.

На Windows после `just build-desktop` задайте `DESKTOP_BIN` и
`DESKTOP_CORE_DIR` – абсолютные пути к каталогу сборки и каталогу
с herdr-core.exe, ConPTY, лицензией и уведомлениями. Для проверки
установки, обновления и отката выполните

```powershell
cargo test --locked -p refresh --lib windows::tests::two_local_packages_switch_and_restore_the_installed_windows_commands -- --ignored --exact
```

Тест упаковывает одни и те же бинарники с двумя номерами версии.
Он использует временный профиль и подменяет сетевые ответы и проверку
подписи. После каждого переключения тест запрашивает версию через
установленную команду и проверяет, что после удаления остался черновик.
Если задана `HERDR_DESKTOP_TEST_PACKAGES`, тест берёт готовые пакеты из
её подкаталогов `v1.0.0` и `v1.1.0` во временном каталоге системы.

Для проверки локального ZIP на Linux выполните
`bash scripts/desktop-offline /путь/к/candidate .evidence/offline`.
Укажите новый каталог для отчёта. Нужны Bash, bsdtar, bubblewrap,
Xvfb с xvfb-run, ImageMagick, ps и драйвер Vulkan. Скрипт проверяет
контрольные суммы, распаковывает доверенную сборку во временный профиль,
запускает окно без сети и сохраняет снимок, журнал и RSS процессов.
Проверка не устанавливает приложение. Она не подтверждает происхождение
пакета и не заменяет сравнение производительности.

В WSL некоторые проверки для обычного Linux ожидают другие пути и доступность
вложений. Проверяйте эти режимы по отдельности. В отчёте указывайте режим,
ревизию, результат и ссылку на задачу. Запуск теста GPUI сам по себе
не подтверждает визуальное совпадение с Kit.

## Что входит в реестр

Реестр содержит 1562 исходных ID в 32 разделах и 29 проверок по
[решению владельца в #4][decision]. В исходном реестре у всех строк стоит
`not-run`. Результаты проверок по ревизиям собраны в [карте переноса](https://github.com/verf1x/herdr-app/issues/9) и дочерних задачах.

- [Исходная матрица](parity-baseline.jsonl) хранит одну запись на строку.
  `source` ведёт к точной строке Herdr Native. `kitCode` и `kitTest`
  сохраняют ссылки из столбцов «In herdr-kit» и «Checked there».
  `expected` сохраняет описание поведения. Чтобы подготовить конкретные
  шаги, возьмите условия из описания и пример из указанного теста, если
  он есть. Исходные столбцы «Test here» и «State» относятся к Native
  и в реестр приёмки форка не перенесены.
- [Согласованные сценарии](parity-scenarios.json) задают действия,
  ожидаемый результат и способ проверки. `related` привязывает исходные
  ID к общей проверке. При расхождении действует [решение #4][decision].
  Например, `DESK-18` задаёт правила поставки для `UP-14` – `UP-17`.
  `exclusion` означает проверку согласованного исключения. `deferred`
  означает мобильную проверку после приёмки десктопа.

40 строк `NC` находятся за пределами исходных 1562. Источник описывает
в них обходные пути и ограничения реализации мода и указывает, какое
поведение они защищали. Они доступны в [разделе Not carried over][nc].

`desktop` означает Windows и Linux. `windows-wsl` означает проверку
на Windows, с WSL для сценариев, которые её затрагивают. Условия
конкретной платформы из исходного описания сохраняются. `mobile`
означает Android и PWA после приёмки десктопа. На macOS проверяется
существующая совместимость. Когда начнётся приёмка, к результатам
нужно приложить ревизию, платформу, проверку и свидетельства по ID.

## Источники дополнительных проверок

- Пользовательский Kit закреплён на [123d489][kit]. Отличия описаны в
  [исследовании #2][kit-research].
- Уникальные возможности Native и отличия от официальной версии описаны
  в [исследовании #3][native-research]. Проверки официального Herdr
  опираются на [поиск вкладок по панелям и терминалам][search] (`DESK-20`),
  [подтверждение модов проекта][mods] (`DESK-5`) и
  [прокрутку страниц терминала на Windows][scroll] (`DESK-21`).
- Мобильные проверки опираются на [спецификацию Kit][mobile] и этапы
  [№5][mobile-first] – [№14][mobile-last]. Протокол учитывается с начала
  проектирования. Целевые репозитории после приёмки десктопа –
  `herdr-mobile` для Android и PWA и `herdr-relay` для VPS.

## Сравнение пустых окон

На Linux соберите версии Kit, Native и переноса в одинаковом профиле.
Скрипт использует отдельный каталог в /var/tmp, Xvfb, программный Vulkan,
пространства имён Linux и Python 3 с libX11. Сеть ограничена локальным
интерфейсом. Для Kit нужны классический клиент, herdr-core, herdr-kitd
и каталог herdr/mods/kit той же ревизии. Для Native и переноса нужны
бинарники окна и движка.

```sh
bash scripts/kit-reference.sh "$APP" "$CORE" "$KITD" "$KIT_MOD"
bash scripts/kit-reference.sh "$APP" "$ENGINE" "$CORE"
bash scripts/kit-reference.sh "$DESK" "$ENGINE"
bash scripts/desktop-warm "$SCRATCH"
```

В последнюю команду передайте временный каталог из первой строки вывода
нужного запуска. Используйте только созданные вами профили. Для каждого
окна сделайте несколько повторов в разном порядке. Скрипт измеряет время
до появления ненулевого цвета в центре экрана и через пять секунд
суммирует RSS процессов Herdr. Общая память при этом учитывается несколько
раз. Это замер первого кадра. Готовность к вводу, работу агентов и
прокрутку длинной истории проверяйте отдельно.

Для Stillglass повторите первые два запуска с флагом `--stillglass`.
В Kit скрипт выбирает раскладку `kit-stillglass`, в новом окне – тему
в отдельном `window.json`. Сравнивайте снимки при исходном размере
1180 × 780. Проверьте отступы боковой панели, заголовок, границу и
заливку поля ввода.

```sh
bash scripts/kit-reference.sh --stillglass "$APP" "$CORE" "$KITD" "$KIT_MOD"
bash scripts/kit-reference.sh --stillglass "$APP" "$ENGINE" "$CORE"
```

## Воспроизведение

[Сопоставление реестра с журналами тестов](coverage.md) помогает найти
пропуски. Для приёмки каждой строки нужны ревизия и результат проверки.

Для локальной проверки достаточно Node.js и файлов этого репозитория.

```sh
node scripts/desktop-parity.mjs check
node --test scripts/desktop-parity.test.mjs scripts/desktop-coverage.test.mjs
```

Для сверки с источником нужен локальный клон Herdr Native с ревизией
`dacf1bc53c9047129b4af040428d4029a33ef4cb`. Команда `check-source`
сравнивает результат импорта с сохранённой матрицей. `import` заново
записывает только исходную матрицу.

```sh
node scripts/desktop-parity.mjs check-source /path/to/herdr-native
node scripts/desktop-parity.mjs import /path/to/herdr-native
```

Матрица адаптирована из [Herdr Native][matrix], автор Kirill Sachkov,
под [Apache-2.0](../../LICENSE). Ссылки на код и тесты описывают
Herdr Kit 0.24.2 (`70b9f80`). Уведомление об авторстве и лицензия
[Herdr Kit MIT](herdr-kit-MIT.txt) сохранены из Native.

[decision]: https://github.com/verf1x/herdr-app/issues/4#issuecomment-8285248694
[matrix]: https://github.com/KirillSachkov/herdr-native/blob/dacf1bc53c9047129b4af040428d4029a33ef4cb/docs/native/parity.md
[nc]: https://github.com/KirillSachkov/herdr-native/blob/dacf1bc53c9047129b4af040428d4029a33ef4cb/docs/native/parity.md#not-carried-over
[kit]: https://github.com/verf1x/herdr-kit/tree/123d489b1b3838e0b8b0da0fec9d65c7d864fde6
[kit-research]: https://github.com/verf1x/herdr-app/issues/2
[native-research]: https://github.com/verf1x/herdr-app/issues/3
[search]: https://github.com/herdrdev/herdr-app/commit/c9587888
[mods]: https://github.com/herdrdev/herdr-app/commit/b023a391
[scroll]: https://github.com/herdrdev/herdr-app/commit/4781594c
[mobile]: https://github.com/verf1x/herdr-kit/issues/3
[mobile-first]: https://github.com/verf1x/herdr-kit/issues/5
[mobile-last]: https://github.com/verf1x/herdr-kit/issues/14
