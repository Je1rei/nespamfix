using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Threading;
using NetFix.Services;
using Button = System.Windows.Controls.Button;

namespace NetFix.Views;

public partial class GameDiagnosticsWindow : Window
{
    private static readonly string Folder = Path.Combine(ForkIdentity.DataRoot,"logs","games");
    private readonly DispatcherTimer _timer = new() { Interval = TimeSpan.FromSeconds(2) };
    private readonly Stopwatch _clock = new();
    private GameObservation? _log;
    private string _target = "";
    private bool _reading;
    private TimeSpan? _fault;

    internal GameDiagnosticsWindow()
    {
        InitializeComponent();
        _timer.Tick += Tick;
        Closed += (_,_) => Stop();
    }
    private void Header_Drag(object sender,System.Windows.Input.MouseButtonEventArgs e)
    {
        if (e.LeftButton == System.Windows.Input.MouseButtonState.Pressed) DragMove();
    }
    private void Close_Click(object sender,RoutedEventArgs e) => Close();
    private void Minimize_Click(object sender,RoutedEventArgs e) => WindowState = WindowState.Minimized;
    private void Browse_Click(object sender,RoutedEventArgs e)
    {
        var dialog = new Microsoft.Win32.OpenFileDialog { Filter = "Приложения|*.exe" };
        if (dialog.ShowDialog(this) == true) Game.Text = Path.GetFileName(dialog.FileName);
    }

    private void Start_Click(object sender,RoutedEventArgs e)
    {
        if (_timer.IsEnabled) { Stop(); return; }
        _target = GameObservation.Normalize(Game.Text);
        if (_target.Length == 0) { Info.Text = "Введите имя процесса или выберите файл игры."; return; }
        try
        {
            _log = new GameObservation(_target, Folder);
            var root = ZapretPaths.ActiveRoot;
            var config = ZapretConfigService.LoadCache()?.CurrentConfig;
            _log.Add($"Выбрано: {Path.GetFileName(config) ?? "—"} · Steam {SteamRules.Label(SteamRules.GetMode(root))} · игровой фильтр {ZapretOptionsService.GetGameFilterMode(root)} · IPSet {ZapretOptionsService.GetIPSetMode(root,out _)}");
        }
        catch (Exception) { Info.Text = "Не удалось создать отчёт. Проверьте доступ к папке журналов."; return; }
        _fault = null;
        Game.IsEnabled = Browse.IsEnabled = false;
        Marks.IsEnabled = ReportBtn.IsEnabled = true;
        StartBtn.Content = "Остановить";
        State.Text = "Идёт запись";
        State.SetResourceReference(ForegroundProperty,"BrushSuccess");
        Info.Text = "Можно свернуть окно. Отчёт сохраняется на этом ПК. По процессу ExitLag нельзя определить маршрут игры.";
        Events.Text = _log.Recent;
        _clock.Restart();
        _timer.Start();
        Tick(this,EventArgs.Empty);
    }

    private async void Tick(object? sender,EventArgs e)
    {
        if (_reading || !_timer.IsEnabled || _log is not { } log) return;
        _reading = true;
        try
        {
            Clock.Text = _clock.Elapsed.ToString(@"hh\:mm\:ss");
            if (_clock.Elapsed.TotalHours >= 2) { Stop(); return; }
            var target = _target;
            var sample = await Task.Run(() => GameObservation.Capture(target));
            if (!_timer.IsEnabled || log != _log) return;
            log.Accept(sample);
            State.Text = sample.Processes == 0 ? "Ожидаем запуск игры" : "Идёт запись";
            Stats.Text = $"Процессов {sample.Processes}   ·   TCP {sample.Tcp}   ·   UDP {sample.Udp}";
            Network.Text = sample.Environment;
            Events.Text = log.Recent;
            if (_fault is { } time && (_clock.Elapsed - time).TotalSeconds >= 30)
            {
                Info.Text = "После сбоя прошло 30 секунд. Можно остановить запись и открыть отчёт.";
                _fault = null;
            }
        }
        catch (Exception ex)
        {
            if (_timer.IsEnabled && log == _log)
            {
                State.Text = "Не удалось получить снимок";
                Save(() => log.Add("Пропуск снимка · " + ex.GetType().Name));
            }
        }
        finally { _reading = false; }
    }

    private void Mark_Click(object sender,RoutedEventArgs e)
    {
        if (!_timer.IsEnabled || _log == null || sender is not Button button) return;
        if (button == Fault)
        {
            _fault = _clock.Elapsed;
            Info.Text = "Сбой отмечен. Подождите 30 секунд, чтобы записать восстановление связи.";
        }
        Save(() => _log.Mark(button.Content.ToString()!));
        Events.Text = _log.Recent;
    }

    private void Save(Action write)
    {
        try { write(); }
        catch (Exception)
        {
            _timer.Stop();
            ResetControls();
            State.Text = "Запись прервана";
            Info.Text = "Не удалось сохранить событие. Проверьте свободное место и доступ к журналам.";
        }
    }

    private void ResetControls()
    {
        _clock.Stop();
        Marks.IsEnabled = false;
        Game.IsEnabled = Browse.IsEnabled = true;
        StartBtn.Content = "Новая запись";
        State.SetResourceReference(ForegroundProperty,"BrushTextPrimary");
    }
    private void Stop()
    {
        if (!_timer.IsEnabled || _log == null) return;
        _timer.Stop();
        ResetControls();
        State.Text = "Запись завершена";
        Info.Text = _log.Seen ? $"Снимков: {_log.Samples} · отмечено сбоев: {_log.Errors}. Отчёт сохранён на этом ПК." :
            "Процесс игры не обнаружен. Проверьте имя файла и повторите запись.";
        Save(() => _log.Add(Info.Text));
        Events.Text = _log.Recent;
    }
    private void Report_Click(object sender,RoutedEventArgs e) => Open(_log?.FileName);
    private void Folder_Click(object sender,RoutedEventArgs e) => Open(Folder);
    private void Open(string? path)
    {
        if (path == null) return;
        try
        {
            Directory.CreateDirectory(Folder);
            Process.Start(new ProcessStartInfo(path) { UseShellExecute = true });
        }
        catch { Info.Text = "Не удалось открыть журнал. Папка записей — " + Folder; }
    }
}
