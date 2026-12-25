using System.Buffers.Binary;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;

namespace NetFix.Services;

// The portable proxy accepts Telegram's dd (padded intermediate) transport.
// Only the public req_pq_multi round trip is needed. Stop at resPQ, before
// authorization, without accessing a Telegram account, session or messages.
// https://core.telegram.org/mtproto/mtproto-transports
internal static class TgRouteProbe
{
    internal static async Task<ServerResult> CheckAsync(SiteTarget target, CancellationToken token)
    {
        short dc = short.Parse(new Uri(target.Url).AbsolutePath[1..], System.Globalization.CultureInfo.InvariantCulture);
        ServerResult Result(bool ok, string detail) =>
            new("site:" + target.Url, "Telegram", target.Name, "TGWS", ok, detail) { Retryable = false };
        var clock = Stopwatch.StartNew();
        using var limit = CancellationTokenSource.CreateLinkedTokenSource(token);
        limit.CancelAfter(TimeSpan.FromSeconds(8));
        try
        {
            string path = TgWsProxySettingsService.PathFor(TgProxyConflicts.Expected);
            if (!File.Exists(path)) return Result(false, "TGWS не настроен");
            var cfg = TgProxyConfig.Read(path).Values;
            if (cfg["host"]?.ToString() is not ("127.0.0.1" or "0.0.0.0") ||
                !int.TryParse(cfg["port"]?.ToString(), out int port) || port is < 1 or > 65535 ||
                cfg["secret"]?.ToString() is not { Length: 32 } secret ||
                !string.IsNullOrEmpty(cfg["fake_tls_domain"]?.ToString()))
                return Result(false, "Требуется локальный профиль TGWS без Fake TLS");

            using var client = new TcpClient(AddressFamily.InterNetwork);
            await client.ConnectAsync(IPAddress.Loopback, port, limit.Token);
            // Confirm ownership of this accepted connection before transmitting any data.
            int local = ((IPEndPoint)client.Client.LocalEndPoint!).Port;
            var peer = ConnectionAnalysisService.HomeTcpConnections().FirstOrDefault(s =>
                s.LocalPort == port && s.RemotePort == local && s.LocalAddress == "127.0.0.1" &&
                s.RemoteAddress == "127.0.0.1" && s.State == "ESTABLISHED");
            if (peer == null) return Result(false, "Не подтверждено подключение к TGWS");
            using var owner = Process.GetProcessById(peer.ProcessId);
            if (!TgProxyConflicts.Managed(owner, owner.MainModule?.FileName ?? ""))
                return Result(false, "Порт занят другим приложением");
            byte[] key = Convert.FromHexString(secret);
            try
            {
                bool ok = await RoundTrip(client.GetStream(), dc, key, limit.Token);
                return Result(ok, ok ? $"TGWS · ответ Telegram · {clock.ElapsedMilliseconds} мс" : "TGWS · неверный ответ Telegram");
            }
            finally { CryptographicOperations.ZeroMemory(key); }
        }
        catch (OperationCanceledException) when (!token.IsCancellationRequested) { return Result(false, "TGWS · нет ответа за 8 с") with { Transient = true }; }
        catch (SocketException e) when (e.SocketErrorCode == SocketError.ConnectionRefused) { return Result(false, "TGWS не запущен. Включите прокси в «Сервисах»."); }
        catch (Exception ex) when (ex is IOException or SocketException or UnauthorizedAccessException or
            InvalidOperationException or ArgumentException or FormatException or System.Text.Json.JsonException or System.ComponentModel.Win32Exception)
        { return Result(false, "TGWS · не удалось подтвердить связь с Telegram") with { Transient = ex is IOException or SocketException }; }
    }

    private static async Task<bool> RoundTrip(NetworkStream stream, short dc, byte[] secret, CancellationToken ct)
    {
        int padding = RandomNumberGenerator.GetInt32(16);
        byte[] packet = RandomNumberGenerator.GetBytes(64 + 4 + 40 + padding);
        // Keep clear header bytes outside the reserved transport prefixes.
        packet[0] = (byte)RandomNumberGenerator.GetInt32(1, 64);
        packet[4] |= 1;
        byte[] forward = packet[8..56], reverse = forward.Reverse().ToArray();
        packet.AsSpan(56, 4).Fill(0xdd);
        BinaryPrimitives.WriteInt16LittleEndian(packet.AsSpan(60), dc);
        BinaryPrimitives.WriteInt32LittleEndian(packet.AsSpan(64), 40 + padding);
        packet.AsSpan(68, 8).Clear();
        long now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
        long id = ((now / 1000) << 32) | (((now % 1000) << 32) / 1000 & ~3L);
        BinaryPrimitives.WriteInt64LittleEndian(packet.AsSpan(76), id);
        BinaryPrimitives.WriteInt32LittleEndian(packet.AsSpan(84), 20);
        BinaryPrimitives.WriteUInt32LittleEndian(packet.AsSpan(88), 0xbe7e8ef1);
        byte[] nonce = packet[92..108];
        Transform(packet, forward, secret, 56);
        await stream.WriteAsync(packet, ct);
        byte[] reply = new byte[4];
        await stream.ReadExactlyAsync(reply, ct);
        var length = (byte[])reply.Clone();
        Transform(length, reverse, secret, 0);
        int size = BinaryPrimitives.ReadInt32LittleEndian(length);
        if (size is < 60 or > 4096) return false;
        Array.Resize(ref reply, size + 4);
        await stream.ReadExactlyAsync(reply.AsMemory(4), ct);
        Transform(reply, reverse, secret, 0);
        int body = BinaryPrimitives.ReadInt32LittleEndian(reply.AsSpan(20));
        // The unencrypted envelope may also contain padding beyond its declared body.
        // Match resPQ and the fresh nonce within the bounded frame.
        return body >= 56 && body % 4 == 0 && body <= size - 20 &&
            BinaryPrimitives.ReadInt64LittleEndian(reply.AsSpan(4)) == 0 &&
            BinaryPrimitives.ReadUInt32LittleEndian(reply.AsSpan(24)) == 0x05162463 &&
            reply.AsSpan(28,16).SequenceEqual(nonce);
    }

    // MTProxy transport uses AES-CTR with independent counters in each direction.
    private static void Transform(byte[] data, byte[] seed, byte[] secret, int skip)
    {
        using var aes = Aes.Create();
        byte[] material = [.. seed.AsSpan(0,32), .. secret];
        aes.Key = SHA256.HashData(material);
        CryptographicOperations.ZeroMemory(material);
        byte[] counter = seed[32..];
        Span<byte> block = stackalloc byte[16];
        for (int i = 0; i < data.Length; i += 16)
        {
            aes.EncryptEcb(counter, block, PaddingMode.None);
            for (int j = Math.Max(0, skip - i); j < 16 && i + j < data.Length; j++) data[i+j] ^= block[j];
            for (int k = 15; k >= 0 && ++counter[k] == 0; k--) { }
        }
    }
}
