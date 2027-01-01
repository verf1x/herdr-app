# Orbit для Codex

Отдельный компонент DESK-4. Приложение его не поставляет и не загружает.
Пока доступен базовый вид с SVG из herdr-kit. В тестовом окне можно выбрать одну из двух моделей. Осталось подключить меню к реальному каталогу и перенести сцену OrbitScene.

## Подключение

При каждом открытии меню хост создаёт экземпляр через
`createOrbit({ read, choose, focus, close })` из `view.js`.

- `read()` возвращает `{ catalog, set, actual }`. Здесь catalog – раздел Codex
  с полями models, now и необязательным orbit (order, anchors, planets).
  У модели есть id и необязательные name, efforts (строки), speeds (id и name).
  В set и now лежат model, effort и speed. Приоритет модели – set.model,
  затем actual (строка), затем now.model. Хост обновляет данные и перерисовывает меню.
- `choose(cx, patch)` применяет только переданные поля. При смене модели
  effort со значением null сбрасывает усилие, speed со значением default
  возвращает обычную скорость. Orbit не хранит копию выбора.
- `focus()` возвращает фокус, `close(cx)` закрывает меню.
- `render(t)` возвращает элемент GPUI шириной 332 пикселя. Цвета темы –
  foreground, muted, selected, hover, surface и accent. Путь к четырём SVG –
  `mods/orbit/orbit-0.svg` … `mods/orbit/orbit-3.svg`.
- `key(key, cx)` возвращает true для обработанной клавиши. left и right
  листают модели. Нажатие на планету открывает все версии. В этом списке
  стрелки остаются у хоста. escape возвращает к планетам, затем закрывает меню.

Если order пуст или содержит только неизвестные модели, Orbit берёт порядок
из models. Записи default скрыты. Хост отвечает за загрузку каталога и ошибки.

Из корня репозитория запустите `node --test extras/orbit/orbit.test.js`.
Тесты проверяют выбор и навигацию без GPUI.

Для проверки в GPUI скопируйте каталог orbit в mods временного профиля. В копии положите fixtures/main.js рядом с view.js и создайте mod.json с содержимым `{"title":"Orbit","place":"none"}`. Запустите `herdr-app check` с путём к копии. В тестовой раскладке добавьте блок orbit. В окне нажмите Earth и проверьте, что выделение перешло с Mars на Earth. Этот пример не подключается к Codex.

Логика и SVG взяты из herdr-kit, ревизия 123d489, файлы
`herdr/mods/kit/{picker.js,choice.js,orbit-*.svg}`. Лицензия MIT – в LICENSE.
