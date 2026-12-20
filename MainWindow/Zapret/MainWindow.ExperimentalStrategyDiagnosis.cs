using System.Diagnostics;
using System.Windows;
using System.Windows.Automation;
using System.Windows.Controls;
using NetFix.Services;
using RadioButton = System.Windows.Controls.RadioButton;
using TextBlock = System.Windows.Controls.TextBlock;

namespace NetFix;

public partial class MainWindow
{
    private void ShowExperimentalDiagnosisQuestion(ExperimentalStrategyScan.Report report,
        List<KeyValuePair<string, string>> answers, string? restoredAnswer = null)
    {
        var savedAnswers = answers.ToDictionary(answer => answer.Key, answer => answer.Value, StringComparer.Ordinal);
        var question = ExperimentalStrategyDiagnosis.NextQuestion(savedAnswers);
        if (question is null)
        {
            _ = SaveExperimentalDiagnosisAsync(report, savedAnswers);
            return;
        }

        string? selected = null;
        var choices = new StackPanel();
        var prompt = FaqText("Выберите ответ.", 12, primary: false, top: 3);
        prompt.SetResourceReference(TextBlock.ForegroundProperty, "BrushWarning");
        AutomationProperties.SetLiveSetting(prompt, AutomationLiveSetting.Polite);
        prompt.Visibility = Visibility.Hidden;
        string groupName = "ExperimentalDiagnosis" + Guid.NewGuid().ToString("N");
        foreach (var option in question.Options)
        {
            var choice = new RadioButton
            {
                Style = (Style)FindResource("OnboardChoiceCard"),
                GroupName = groupName,
                MinHeight = 50,
                Margin = new Thickness(0, 0, 0, 5),
                Padding = new Thickness(13, 9, 47, 9),
                Content = FaqText(option.Label, 13, primary: true),
            };
            AutomationProperties.SetName(choice, option.Label);
            choice.Checked += (_, _) =>
            {
                selected = option.Id;
                prompt.Visibility = Visibility.Hidden;
            };
            choice.IsChecked = option.Id == restoredAnswer;
            choices.Children.Add(choice);
        }

        var panel = new StackPanel
        {
            Children =
            {
                new ScrollViewer
                {
                    Style = (Style)FindResource("GutterScrollViewer"),
                    MaxHeight = Math.Clamp(ActualHeight - 284, 140, 320),
                    VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                    HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
                    Content = choices,
                },
                prompt,
            },
        };
        void Back()
        {
            if (answers.Count == 0)
            {
                ShowExperimentalStrategyResult(report);
                return;
            }

            var previous = answers[^1];
            answers.RemoveAt(answers.Count - 1);
            ShowExperimentalDiagnosisQuestion(report, answers, previous.Value);
        }
        bool CanAdvance()
        {
            if (selected is not null) return true;
            prompt.Visibility = Visibility.Visible;
            return false;
        }
        void Advance()
        {
            if (selected is null) return;
            answers.Add(KeyValuePair.Create(question.Key, selected));
            ShowExperimentalDiagnosisQuestion(report, answers);
        }

        ShowDialogCard(question.Title, question.Hint ?? "Выберите, что происходит в приложении или браузере.",
            "LucideInfo", DialogTone.Normal, "Далее", Advance, secondaryText: "Назад", onSecondary: Back,
            onDismiss: () => ShowExperimentalStrategyResult(report), canClose: CanAdvance, wideContent: panel, width: 490);
    }

    private async Task SaveExperimentalDiagnosisAsync(ExperimentalStrategyScan.Report report,
        IReadOnlyDictionary<string, string> answers)
    {
        try
        {
            var result = await ExperimentalStrategyDiagnosis.SaveAsync(report, answers);
            if (Dispatcher.HasShutdownStarted) return;
            var findings = new StackPanel();
            foreach (var finding in result.Findings)
                findings.Children.Add(FaqText(finding, 12.5, primary: false, top: 6));
            UIElement? details = findings.Children.Count > 0
                ? new ScrollViewer
                {
                    Style = (Style)FindResource("GutterScrollViewer"),
                    MaxHeight = Math.Clamp(ActualHeight - 310, 120, 310),
                    VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
                    HorizontalScrollBarVisibility = ScrollBarVisibility.Disabled,
                    Content = findings,
                }
                : null;
            ShowDialogCard("Диагностика завершена", result.Summary, "LucideFileText", DialogTone.Normal,
                "Открыть отчёт", () => Process.Start(new ProcessStartInfo(result.ReportPath) { UseShellExecute = true })?.Dispose(),
                secondaryText: "К результатам", onSecondary: () => ShowExperimentalStrategyResult(report),
                onDismiss: () => ShowExperimentalStrategyResult(report), wideContent: details, width: 520);
        }
        catch (Exception ex) when (ex is System.IO.IOException or UnauthorizedAccessException or ArgumentException or InvalidOperationException)
        {
            if (Dispatcher.HasShutdownStarted) return;
            ShowDialogCard("Отчёт о проблеме не сохранён", "Ответы не удалось записать в локальный журнал Nespamfix.",
                "LucideTriangleAlert", DialogTone.Warning, "К результатам", () => ShowExperimentalStrategyResult(report),
                secondaryText: null, onDismiss: () => ShowExperimentalStrategyResult(report));
        }
    }
}
