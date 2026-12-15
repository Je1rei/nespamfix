using System.IO;

namespace NetFix.Services;

// The counters describe a Telegram media DC, not an individual Telegram document.
// Multiple sockets for the same DC are normal when downloading in parallel.
internal sealed class TgProxyMeter
{
    internal const int MiB = 1 << 20;
    internal const int Warmup = 2 * MiB;
    internal const int Target = 32 * MiB;
    internal const int WaitSeconds = 45;
    internal const int LimitSeconds = 120;

    readonly Dictionary<int, long> _totals = [];
    double _previous, _lastData;
    double? _start;
    int _dc, _intervals;

    internal TgProxyTransfer Advance(double now, Dictionary<int, long> received)
    {
        if (now < _previous || !double.IsFinite(now))
            throw new InvalidDataException("Сбой таймера. Повторите замер.");
        if (_start == null && now > WaitSeconds)
            throw new InvalidDataException("Загрузка не началась. Проверьте прокси в Telegram и выберите файл, которого нет в кэше.");
        if (_start != null && (now - _lastData > 12 || now - _start > LimitSeconds))
            throw new InvalidDataException("Не удалось получить 32 МБ. Проверьте, что файл ещё скачивается, и повторите замер.");

        foreach (var (dc, delta) in received)
        {
            if (delta <= 0) continue;
            long before = _totals.GetValueOrDefault(dc);
            long after = _totals[dc] = before + delta;
            if (after < Warmup) continue;
            if (_dc != 0 && dc != _dc)
                throw new InvalidDataException("Идут загрузки из разных дата-центров. Оставьте одну и повторите замер.");

            // Interpolate both boundaries within the polling interval. The wait
            // before downloading and any bytes past the target don't affect the rate.
            double Crossing(long bytes) => _previous + (now - _previous) * (bytes - before) / delta;
            _dc = dc;
            _lastData = now;
            _start ??= Crossing(Warmup);
            _intervals++;
        }

        long bytes = _dc == 0 ? 0 : _totals[_dc] - Warmup;
        if (bytes >= Target)
        {
            double end = now - (now - _previous) * (bytes - Target) / received[_dc];
            double duration = end - _start!.Value;
            if (_intervals < 3 || duration < 0.2)
                throw new InvalidDataException("Данные пришли слишком быстро для точного замера. Повторите попытку.");
            return new(Target, duration, _dc);
        }

        _previous = now;
        return _start is double start ? new(bytes, now - start, _dc) :
            new(_totals.Values.DefaultIfEmpty().Max(), now, 0);
    }
}
