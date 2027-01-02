# Какие проверки запускались отдельно

В `.evidence/desktop-coverage.json` отметка `ignored` относится к общему прогону. Часть тестов родитель запускает отдельно с `--exact` и `--ignored`. Ниже указаны строки локальных журналов из `.evidence/`. Для оконных тестов первая цифра относится к `window-desk239-wsl.log`, вторая – к `window-desk239-linux.log`.

| Сценарии | Проверка | Что подтверждают журналы |
| --- | --- | --- |
| CO-1, SE-8, TB-2 | `desktop::profile` | [`roundtrip`](../../src/native/tests/desktop.rs#L116) проверил первый и повторный запуск профиля в обеих темах. См. `desktop240-light.log`, строки 4–5 и 14, и `desktop240-dark.log`, строки 4–6. |
| LA-3, LA-8 | `access::spoken_languages` | [`menus_and_icon_tabs_expose_names_states_and_actions_in_both_languages`](../../crates/desk/tests/window/access.rs#L660) прошёл на строках 55 / 56. Вывод двух дочерних тестов перемешан с общим, но виден итог `2 passed` на строках 52 / 54. |
| LA-2 | `project_settings::search_after_language_switch` | `settings_search_keeps_layout_and_default_choices_in_both_languages` прошёл – 615 / 615. |
| LI-16 | `limits::resets::token_sums` | `sums_keep_small_exact_counts_and_round_large_ones_in_each_language` прошёл – 499 / 497. |
| LI-24 | `limits::resets::zoomed` | `reset_controls_are_reachable_in_both_languages_at_triple_zoom` прошёл – 508 / 507. |
| WI-9, WI-10 | `field::wsl_window` | [`wsl_maps_picked_dropped_and_pasted_files_before_sending`](../../crates/desk/tests/window/field.rs#L210) прошёл – 367 / 367. Окно преобразовало пути для тестового дистрибутива `Shop`. |
| WI-9, WI-10 | `wsl::a_selected_linux_agent_handles_files_images_and_replies` | Запуск агента из Windows не подтверждён. В `win-engine76.log` на строке 16 стоит `ignored`. |
| FI-123 | `chromium::pipe::tests::a_private_browser_answers_on_the_pipe_then_exits_with_its_profile` | В `web65-regular.log` на строке 7 стоит `ignored`. В `web65-ignored.log` на строках 2–16 прошли шесть других тестов Chromium. В отдельном прогоне на 40b57fa0 установленный Chromium ответил через канал и завершился с удалением временного профиля. См. `web261.log`, строки 2–5. Тест работал без сети и с изолированным HOME. |

Для LA-2, LI-16 и LI-24 [общая функция запуска](../../crates/desk/tests/window/main.rs#L66) требует успешного завершения и ровно одного пройденного теста. Таблица дополняет [отчёт о приёмке](acceptance.md). Статусы сценариев в реестре сохранены.
