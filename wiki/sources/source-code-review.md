---
type: source
title: "Обзор исходников и сборки"
tags: [source, architecture, build]
sources: []
created: 2026-12-12
updated: 2026-12-12
---

Карта составлена чтением дерева `E:/Projects/Telegram/Nespamfix`, `NetFix.csproj`, `Build-Candidate.ps1`, `AppVersion.cs`, `Tools/Installer/Nespamfix.iss`, `Tools/Installer/Migration.ps1`, `Services/NetFixTransition.cs`, `Services/UpdateInstaller.cs` и ключевых файлов `Services/`, `MainWindow/`, `Views/`, `Native/`.

Подтверждено: приложение — WPF/.NET, версия сборки проверяется через MSBuild; `Build-Candidate.ps1` ожидает формат `1.2.1.<номер-сборки>`, собирает архив кандидата и проверяет SHA-256 внешних компонентов. В репозитории есть отдельные сервисы Zapret, VPN, обновлений, резервного копирования и диагностики, а также `Native/Xray` с патчами, `Native/VpnBypass` и `Native/VpnGuard`.

Связанные страницы: [[project-map]], [[installation-and-updates]], [[zapret-and-vpn]].
