using System.IO;
using System.Windows;
using NetFix.Models;
using NetFix.Services;
using MessageBox = System.Windows.MessageBox;

namespace NetFix.Views;

public partial class ZapretConfigWindow
{
    private const string ShareFilter = "Стратегия Nespamfix (*.nespam)|*.nespam";

    private string ShareRoot()
    {
        if (!string.Equals(_zapretPath, ZapretPaths.ActiveServiceBat, StringComparison.OrdinalIgnoreCase) ||
            !ZapretPaths.IsInstalled(ZapretPaths.Active))
            throw new InvalidDataException("Проверьте установку Zapret и заново откройте выбор стратегий.");
        return ZapretPaths.ActiveRoot;
    }

    private void ShareError(Exception ex)
    {
        ServiceDebugLog.Write("share", ex.Message);
        MessageBox.Show(this, ex is System.Text.Json.JsonException ? "Не удалось прочитать файл .nespam. Проверьте формат файла." : ex.Message,
            "Обмен стратегиями", MessageBoxButton.OK, MessageBoxImage.Warning);
    }

    private void ExportStrategy_Click(object sender, RoutedEventArgs e) => ExportStrategy(null);

    private void ExportStrategy(ZapretConfig? config)
    {
        if (_applying || IsTestRunning) return;
        try
        {
            var root = ShareRoot();
            var configs = _cache?.GetSelectableConfigs().Where(c => !c.IsFromMod).ToArray() ?? [];
            if (configs.Length == 0) throw new InvalidDataException("Пока нет стратегий для экспорта.");
            var picker = new StrategyPreviewWindow(configs, config?.Name ?? _selectedConfig) { Owner = this };
            if (picker.ShowDialog() != true) return;
            var selected = picker.Exports;
            var data = StrategyShare.EncodeMany(selected.Select(c => StrategyShare.Export(root, ZapretPaths.Active, c)).ToArray());
            var dialog = new Microsoft.Win32.SaveFileDialog
            {
                Title = "Поделиться стратегией и текущими режимами фильтров",
                Filter = ShareFilter, DefaultExt = ".nespam", AddExtension = true, OverwritePrompt = true,
                FileName = selected.Length == 1 ? Path.GetFileNameWithoutExtension(selected[0].Name) + ".nespam" : $"Nespamfix-{selected.Length}.nespam"
            };
            if (dialog.ShowDialog(this) != true) return;
            if (!Path.GetExtension(dialog.FileName).Equals(".nespam", StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Укажите расширение .nespam.");
            var tmp = dialog.FileName + $".{Guid.NewGuid():N}.tmp";
            try
            {
                File.WriteAllBytes(tmp, data);
                File.Move(tmp, dialog.FileName, overwrite: true);
            }
            finally { File.Delete(tmp); }
        }
        catch (Exception ex) { ShareError(ex); }
    }

    private async void ImportStrategy_Click(object sender, RoutedEventArgs e)
    {
        if (_applying || IsTestRunning || _legacyServiceRemovalInProgress || _shutdownDone) return;
        try
        {
            var dialog = new Microsoft.Win32.OpenFileDialog { Filter = ShareFilter, Title = "Импорт стратегий", Multiselect = true };
            if (dialog.ShowDialog(this) != true) return;
            var root = ShareRoot();
            var previews = StrategyShare.ReadSelection(dialog.FileNames, root, ZapretPaths.Active);
            var window = new StrategyPreviewWindow(previews, _zapretPath) { Owner = this };
            if (window.ShowDialog() != true) return;
            var selected = window.Selection;
            var preview = selected.First().Item;
            var cache = StrategyShare.SaveTested(selected, ShareRoot(), ZapretPaths.Active,
                ZapretConfigService.LoadCache() ?? new ZapretConfigCache());
            _cache = cache;
            _filter = ConfigFilter.All;
            _selectedConfig = preview.File;
            CloseTestPanel(animate: false);
            ShowConfigList(false);
            if (!window.ApplyNow) return;

            _applying = true;
            RootGrid.IsEnabled = false;
            ApplyConfigProgress.Visibility = Visibility.Visible;
            try
            {
                ConfigWasApplied = await ZapretConfigService.ActivateCheckedAsync(_zapretPath, preview.File, cache, preview);
            }
            finally
            {
                _applying = false;
                ApplyConfigProgress.Visibility = Visibility.Collapsed;
                RootGrid.IsEnabled = true;
            }
            if (ConfigWasApplied) Close();
            else MessageBox.Show(this, ZapretConfigService.LastApplyError ?? "Стратегия добавлена, но применить её не удалось.",
                "Импорт стратегии", MessageBoxButton.OK, MessageBoxImage.Warning);
        }
        catch (Exception ex) { ShareError(ex); }
    }
}
