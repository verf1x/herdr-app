# Оконные тесты Windows

Нужны 64-разрядный Python, Git в `Program Files\Git\cmd` на системном диске и существующая папка вне рабочего дерева Git. В PowerShell из корня проекта соберите тесты и подставьте во вторую команду точный путь к `window-*.exe` из вывода Cargo.

```powershell
cargo test --locked -p desk --test window --no-run
python scripts/windows_window_tests.py target/debug/deps/window-0123456789abcdef.exe --scratch D:/Temp
```

Стенд запускает копию тестов на отдельном рабочем столе Windows в Job. В начале он печатает путь к новой папке с журналами `desk.log` и `desk.err`. Они сохраняются и при ошибке. Успех требует нулевого кода выхода, полной сводки и хотя бы одного пройденного теста.

Проверить сам стенд без запуска окон можно командой `python -B -m unittest discover -s scripts -p test_windows_window_tests.py`.
