---
type: concept
title: "Сборка и установщик"
tags: [build, installer, release, verification]
sources: [source-code-review, source-release-git]
created: 2026-12-12
updated: 2026-12-12
---

## Сборка кандидата

`Build-Candidate.ps1` принимает обязательные `-Zapret1`, `-Zapret2`, `-TelegramProxy`, `-NativeSplitDriverPackage`, `-ProxyBridgePackage` и один из `-XrayArchive`/`-XrayFromRelease`; дополнительно — `-NuGetPackages` и `-NoRestore`. Скрипт проверяет SHA-256 компонентов, получает версию через `dotnet msbuild`, собирает C++20 `Native/VpnGuard/VpnGuard.cpp`, проверяет и собирает Go `Native/VpnBypass` для Windows amd64, публикует .NET Release x64 (framework-dependent), добавляет VPN-компоненты и создаёт ZIP в `artifacts/` с именем `Nespamfix-<версия>-win-x64-candidate-<дата-время>.zip`.

Нужны .NET 8 SDK/desktop runtime, Visual Studio C++ x64 toolchain, Go и входные архивы/пакеты с ожидаемыми хэшами. `-XrayFromRelease` — отдельный режим извлечения проверенного ядра из старого релиза; это не равнозначно сборке нового Xray.

## Установщик

`Tools/Installer/Nespamfix.iss` — отдельный Inno Setup-проект. Он проверяет версию, наличие .NET Desktop Runtime 8+, активный процесс, владельца автозапуска и наличие старой копии; перенос и NetFix-решения выполняются отдельными шагами. Для создания Setup нужен `ISCC.exe` и обязательный параметр `/DPayload=<путь-к-распакованному-архиву-кандидата>`. Пример: `ISCC.exe /DPayload="E:\Projects\Telegram\Nespamfix\artifacts\Nespamfix-1.2.1.31-win-x64-candidate-YYYYMMDD-HHMMSS" Tools\Installer\Nespamfix.iss`. `Payload` должен быть каталогом с распакованным архивом, а не ZIP. Результат называется `Nespamfix-1.2.1.31-Setup-win-x64.exe`; каталог вывода определяется настройками Inno Setup. Сам установщик по умолчанию ставит приложение в `{autopf}\Nespamfix` (обычно `%ProgramFiles%\Nespamfix`). Архив кандидата сам по себе не является Setup.

## Ограничения проверки

Скрипт проверяет хэши и успешность сборки, но не доказывает работу сети, подписки, всех стратегий, Chrome/видео или отката. После сборки нужны runtime-проверки из [[diagnostics-and-scenarios]] в отдельной Windows с правами администратора и возможностью восстановления сети. Не публикуйте входные подписки и секреты.

Источник: [[source-code-review]].
