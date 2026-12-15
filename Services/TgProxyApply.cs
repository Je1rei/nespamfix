using System.IO;
using System.Text.Json.Nodes;

namespace NetFix.Services;

internal static class TgProxyApply
{
    internal static async Task<TgProxyConfig> Run(TgProxyConfig before, JsonObject next, bool restart,
        Func<Task> stop, Func<TgProxyConfig, Task> start)
    {
        if (!before.IsCurrent()) throw new InvalidDataException("Настройки изменились. Откройте «Все настройки» и нажмите «Загрузить заново».");
        if (JsonNode.DeepEquals(before.Values, next)) return before;
        if (!restart) return before.Save(next);
        TgProxyConfig.Validate(next);
        await stop();
        TgProxyConfig? saved = null;
        try
        {
            saved = before.Save(next);
            await start(saved);
            return saved;
        }
        catch
        {
            try
            {
                if (saved != null)
                {
                    await stop();
                    saved.Restore(before);
                }
                await start(TgProxyConfig.Read(before.FileName));
            }
            catch
            {
                throw new InvalidDataException("Не удалось восстановить работу TgWsProxy. В разделе «Все настройки» проверьте порт.");
            }
            throw new InvalidDataException("Не удалось применить настройки. Прокси снова работает. Проверьте порт в разделе «Все настройки».");
        }
    }
}
