---
type: concept
title: "Карта проекта и модулей"
tags: [architecture, modules, source]
sources: [source-code-review, source-readme]
created: 2026-12-12
updated: 2026-12-12
---

Nespamfix — WPF-приложение на базе NetFix. Точка входа UI находится в `App.xaml`, `MainWindow.xaml` и частичных классах `MainWindow/`; окна и панели — в `Views/`, модели — в `Models/`, общие сервисы — в `Services/`.

## Основные подсистемы

- **Zapret:** `Services/Zapret*`, `MainWindow/Zapret/`, `Views/ZapretConfigWindow*` — конфигурация, стратегии, запуск службы, пользовательские исключения и диагностика.
- **VPN:** `Services/Vpn/`, `MainWindow/Network/MainWindow.Vpn.cs`, `Native/VpnBypass/`, `Native/VpnGuard/`, `Native/Xray/` — профили, Xray/TUN, маршрутизация приложений и нативные компоненты. Верхнеуровневых `Services/Vpn*.cs` в проверенном дереве нет.
- **Сеть и диагностика:** `MainWindow/Network/`, `DiagnosticsEngine`, `ConnectionAnalysisService`, DNS-сервисы, журналы и проверка сайтов.
- **Жизненный цикл:** `UpdateService`, `UpdateInstaller`, `BackupService`, `CleanupService`, `NetFixTransition`, `AppDataExportService`.
- **Сборка:** `NetFix.sln`, `NetFix.csproj`, `Build-Candidate.ps1`, `AppVersion.cs`.

Это карта файлов, а не утверждение о каждом внутреннем вызове; за поведением следует обращаться к исходникам и тестовым записям.

Источник карты: [[source-code-review]]. Общие сведения о продукте: [[source-readme]].

Процесс сборки и установщика описан в [[build-and-installer]].
