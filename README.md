# Nespamfix Rust 1.2.1.412rust

Предварительная версия для Windows x64. Для установки откройте «Проверить обновления» в [Classic 1.2.1.405](https://github.com/Je1rei/nespamfix/releases/tag/v1.2.1.405) и выберите Rust. Настройки можно перенести обратно в Classic.

## Сборка клиента

Для встроенного измерителя нужен Go (проверено с 1.27.3). Укажите путь к go.exe в NESPAMFIX_GO или добавьте его каталог в PATH. Потребуются Rust для x86_64-pc-windows-msvc, Visual Studio Build Tools с C++ и Windows SDK. В консоли разработчика x64 должны быть доступны rc.exe и fxc.exe. Для GPUI укажите путь к fxc.exe в переменной GPUI_FXC_PATH.

    cargo build --locked --release -p nespam402

В дистрибутиве файл target/release/nespam402.exe переименован в NespamfixRust.exe. Рядом с ним должен находиться target/native402/NespamfixMeter.exe из той же сборки. Клиент проверяет SHA-256 этого файла перед каждым замером. Нативные компоненты находятся в port402/native. Скрипту build.ps1 нужны инструменты MSVC и Go. Зависимости VPN и сервисов поставляются в ZIP релиза. Для запуска используется протокол Classic v1. Прямой запуск EXE не заменяет установку через Classic.

Лицензия проекта приведена в LICENSE. Сведения о сторонних материалах находятся в port402/data/NOTICE.txt и дистрибутиве.
