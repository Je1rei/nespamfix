namespace NetFix.Services;

// A round is one fresh probe of the same candidate against an unchanged baseline.
// Never combine successes from different endpoints into a synthetic report.
internal sealed class TrialRounds
{
    internal const int Limit = 3;
    private readonly Dictionary<string,int> votes = new(StringComparer.Ordinal);
    internal int Count { get; private set; }
    internal int Hits { get; private set; }
    internal bool Confirmed => Hits >= 2;
    internal bool Finished => Confirmed || Count >= Limit;
    private string? lastFailure;

    internal void Add(IEnumerable<string> recovered, string? reason)
    {
        if (Finished) throw new InvalidOperationException("Проверка варианта завершена.");
        Count++;
        if (reason != null) lastFailure = reason;
        foreach (var key in recovered.Distinct(StringComparer.Ordinal))
        {
            votes[key] = votes.GetValueOrDefault(key) + 1;
            Hits = Math.Max(Hits, votes[key]);
        }
    }

    internal string Result => Confirmed ? $"Подтверждён · {Hits} из {Count}" :
        $"Отклонён · {Hits} из {Count}. " + (Hits == 1
            ? "Успех не повторился. " + (lastFailure ?? "В разных раундах ответили разные адреса.")
            : lastFailure ?? "Целевой адрес не ответил.");
}
