# Nespamfix

Nespamfix 1.2.1 — неофициальный форк NetFix для Windows x64, основанный на NetFix 1.2.1. Автор оригинального проекта — [rupleide](https://github.com/rupleide). [Исходный NetFix](https://github.com/rupleide/NetFix) · [Релизы NetFix](https://github.com/rupleide/NetFix/releases) · [NetFix Mobile](https://github.com/rupleide/NetFixMobile).

## Установка и обновление

1. Скачайте ZIP для Windows x64 и распакуйте в отдельную папку. [Релизы Nespamfix](https://github.com/Je1rei/nespamfix/releases)
2. Установите .NET Desktop Runtime 8 x64, если его нет, и запустите `Nespamfix.exe`. Для сетевых компонентов Windows нужны права администратора. [.NET Desktop Runtime 8](https://dotnet.microsoft.com/download/dotnet/8.0)
3. Проверка обновлений доступна в **Настройки → О Nespamfix**. Программа скачивает ZIP из репозитория Nespamfix и сверяет SHA-256. Распакуйте обновление отдельно и закройте текущую версию перед запуском новой.

## Возможности

- Zapret 2 и TgWsProxy.
- VPN с подписками, Xray, TUN, раздельным туннелированием по приложениям и киллсвитчем.
- **Настройки → Экспериментальное → Автоподбор стратегии**. Проверка запускается по кнопке «Начать». Отчёт показывает результаты для вариантов и прямого соединения. Если страницы отвечают, но видео, картинки или голос всё равно не работают, нажмите «Не работает».

## Исходный код и сборка

```powershell
git clone https://github.com/Je1rei/nespamfix.git
cd nespamfix
dotnet build NetFix.csproj -c Release -p:Platform=x64 -p:SkipFallbackCheck=true
```

Для полного пакета нужны .NET SDK, инструменты Visual Studio C++ x64 и официальные архивы сторонних компонентов. `Build-Candidate.ps1` сверяет SHA-256 перед сборкой.

```powershell
.\Build-Candidate.ps1 -Zapret1 'C:\Downloads\zapret-1.10.4.zip' `
    -Zapret2 'C:\Downloads\zapret-discord-youtube-2.0.0.zip' `
    -TelegramProxy 'C:\Downloads\TgWsProxy_windows.exe' `
    -XrayArchive 'C:\Downloads\Xray-windows-64.zip'
```

Используются версии из `Assets/Fallback/metadata.json` и Xray 26.11.9. [Zapret и TgWsProxy от Flowseal](https://github.com/Flowseal) · [Xray-core](https://github.com/XTLS/Xray-core).

Сообщения об ошибках форка принимаются в его репозитории. [Nespamfix Issues](https://github.com/Je1rei/nespamfix/issues)

Лицензия GPL-3.0. Сведения об авторах и сторонних компонентах приведены в [LICENSE](LICENSE), [NOTICE](NOTICE) и [Assets/Licenses](Assets/Licenses).
