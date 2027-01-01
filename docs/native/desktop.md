# Отдельная сборка окна и движка

Исходники перенесены из [Herdr Native](https://github.com/KirillSachkov/herdr-native/tree/dacf1bc53c9047129b4af040428d4029a33ef4cb) на общей базе `31788417`. Лицензия Apache-2.0. Для заимствований из Kit сохранены ссылки в исходниках и [текст MIT](../../licenses/herdr-kit-MIT.txt). Список зависимостей находится в [THIRD-PARTY-NOTICES](../../THIRD-PARTY-NOTICES).

В пакет Desktop входит `herdr-app` под именем `bin/window`. Лаунчер запускает его без аргументов, чтобы приложение выбрало интерфейс по настройке профиля. При проверке пакета лаунчер вызывает `bin/window --native --check WIRE`. Для локальной проверки нужны изолированный дисплей, временный профиль и `herdr-native-engine` рядом с `herdr-app`.

```sh
just build-desktop
cargo build --locked -p engine --example stand-in
cargo test --locked -p engine --test whole -- desktop_does_not_offer_phone_configuration the_draft_origin_outlives_reopening_from_another_client_and_a_restart changing_agent_after_a_read_error_keeps_the_session
cargo test --locked -p refresh
cargo test --locked -p client --test profile
```

Переменная HERDR_NATIVE_HOME задаёт каталог движка. Если она отсутствует, при заданном HERDR_APP_HOME данные хранятся в его подкаталоге desktop. Иначе используется herdr-app/desktop внутри XDG_STATE_HOME или ~/.local/state. Не указывайте пути работающих установок.

Движок сохраняет проекцию чата для удалённых окон через SSH. Интерфейс привязки телефона, команда phone и подключение к мобильному ретранслятору исключены. Мобильный клиент и сервер ждут отдельного поручения.
