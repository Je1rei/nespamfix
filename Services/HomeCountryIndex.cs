using System.Buffers.Binary;
using System.Globalization;
using System.IO;
using System.IO.Compression;
using System.Net;
using System.Text;

namespace NetFix.Services;

internal sealed class HomeCountryIndex
{
    internal sealed record Country(string Code, string Name, double Latitude, double Longitude);
    private readonly Country?[] _countries;
    private readonly byte[] _v4, _v6;
    internal static readonly Lazy<HomeCountryIndex> Shared = new(() => new HomeCountryIndex());

    private HomeCountryIndex()
    {
        using var source = typeof(HomeCountryIndex).Assembly.GetManifestResourceStream("NetFix.HomeMap.gz")
            ?? throw new InvalidDataException("Нет базы стран.");
        using var gzip = new GZipStream(source, CompressionMode.Decompress);
        using var reader = new BinaryReader(gzip);
        _v4 = new byte[checked(reader.ReadInt32() * 5)];
        _v6 = new byte[checked(reader.ReadInt32() * 17)];
        _countries = new Country?[reader.ReadByte() + 1];
        for (int i = 1; i < _countries.Length; i++)
        {
            string code = Encoding.ASCII.GetString(reader.ReadBytes(2));
            string name;
            try { name = new RegionInfo(code).DisplayName; }
            catch (ArgumentException) { name = code; }
            _countries[i] = new(code, name, reader.ReadInt16() / 100d, reader.ReadInt16() / 100d);
        }
        gzip.ReadExactly(_v4);
        gzip.ReadExactly(_v6);
    }

    internal Country? ByCode(string code) =>
        Array.Find(_countries, country => country?.Code == code);

    internal Country? Lookup(IPAddress address)
    {
        if (address.IsIPv4MappedToIPv6) address = address.MapToIPv4();
        Span<byte> buffer = stackalloc byte[16];
        if (!address.TryWriteBytes(buffer, out int size)) return null;
        var ip = buffer[..size];
        if (size == 4)
        {
            if (ip[0] is 0 or 10 or 127 or >= 224 ||
                ip[0] == 100 && ip[1] is >= 64 and <= 127 ||
                ip[0] == 169 && ip[1] == 254 || ip[0] == 172 && ip[1] is >= 16 and <= 31 ||
                ip[0] == 192 && (ip[1] == 168 || ip[1] == 0 && ip[2] is 0 or 2) ||
                ip[0] == 198 && (ip[1] is 18 or 19 || ip[1] == 51 && ip[2] == 100) ||
                ip[0] == 203 && ip[1] == 0 && ip[2] == 113) return null;
        }
        else if ((ip[0] & 0xe0) != 0x20 || BinaryPrimitives.ReadUInt32BigEndian(ip) == 0x20010db8) return null;

        var table = size == 4 ? _v4 : _v6;
        int stride = size + 1, lo = 0, hi = table.Length / stride;
        while (lo < hi)
        {
            int mid = (lo + hi) / 2;
            if (ip.SequenceCompareTo(table.AsSpan(mid * stride, size)) < 0) hi = mid;
            else lo = mid + 1;
        }
        return lo == 0 ? null : _countries[table[lo * stride - 1]];
    }
}
