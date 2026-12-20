using System.Runtime.InteropServices;
using System.IO;
using System.Text.Json;

namespace NetFix.Services;

// The Windows location provider is read on a worker. Never request permissions
// or infer the user's position from the VPN gateway.
internal static class HomeLocation
{
    internal readonly record struct Position(double Latitude, double Longitude, string? City = null)
    {
        public bool Valid => Latitude is >= -90 and <= 90 && Longitude is >= -180 and <= 180;
    }

    // Keep the manual pin local to this computer, separate from exported settings.
    private static readonly string PinFile = Path.Combine(ForkIdentity.DataRoot, "home-location.json");


    internal static Position? LoadManual() => Load(PinFile);

    private static Position? Load(string file)
    {
        try
        {
            if (!File.Exists(file)) return null;
            var point = JsonSerializer.Deserialize<Position?>(File.ReadAllText(file));
            return point is { Valid: true } ? point : null;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException or JsonException) { return null; }
    }

    internal static bool SaveManual(Position? point) => Save(PinFile, point);

    private static bool Save(string file, Position? point)
    {
        try
        {
            if (point == null) File.Delete(file);
            else
            {
                Directory.CreateDirectory(ForkIdentity.DataRoot);
                File.WriteAllText(file + ".tmp", JsonSerializer.Serialize(point));
                File.Move(file + ".tmp", file, true);
            }
            return true;
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { return false; }
    }

    internal static readonly Position Default = new(55.7558, 37.6176, "Москва");

    // City centres, in decimal degrees. The map also permits choosing any other point.
    internal static readonly Position[] Cities =
    [
        Default,
        new(59.9343, 30.3351, "Санкт-Петербург"),
        new(55.0084, 82.9357, "Новосибирск"),
        new(56.8389, 60.6057, "Екатеринбург"),
        new(55.7961, 49.1064, "Казань"),
        new(56.3269, 44.0059, "Нижний Новгород"),
        new(55.1644, 61.4368, "Челябинск"),
        new(54.9885, 73.3242, "Омск"),
        new(53.1959, 50.1002, "Самара"),
        new(47.2357, 39.7015, "Ростов-на-Дону"),
        new(54.7388, 55.9721, "Уфа"),
        new(56.0153, 92.8932, "Красноярск"),
        new(58.0105, 56.2502, "Пермь"),
        new(48.7080, 44.5133, "Волгоград"),
        new(45.0355, 38.9753, "Краснодар"),
        new(51.6608, 39.2003, "Воронеж"),
        new(51.5336, 46.0343, "Саратов"),
        new(57.1522, 65.5272, "Тюмень"),
        new(54.3142, 48.4031, "Ульяновск"),
        new(53.5078, 49.4204, "Тольятти"),
        new(52.2869, 104.3050, "Иркутск"),
        new(56.4977, 84.9744, "Томск"),
        new(53.3474, 83.7784, "Барнаул"),
        new(55.3552, 86.0873, "Кемерово"),
        new(43.1155, 131.8855, "Владивосток"),
        new(48.4802, 135.0719, "Хабаровск"),
        new(54.7104, 20.4522, "Калининград"),
        new(69.0000, 33.1000, "Мурманск"),
        new(64.5393, 40.5170, "Архангельск"),
        new(43.5855, 39.7231, "Сочи"),
        new(57.6261, 39.8845, "Ярославль"),
        new(56.8587, 35.9176, "Тверь"),
        new(54.6296, 39.7415, "Рязань"),
        new(53.1959, 45.0183, "Пенза"),
        new(54.1930, 37.6173, "Тула"),
        new(58.5228, 31.2690, "Великий Новгород"),
        new(62.0272, 129.7326, "Якутск"),
        new(53.9006, 27.5590, "Минск"),
        new(43.2389, 76.8897, "Алматы"),
        new(51.1694, 71.4491, "Астана"),
        new(41.2995, 69.2401, "Ташкент"),
        new(42.8746, 74.5698, "Бишкек"),
        new(40.1792, 44.4991, "Ереван"),
        new(41.7151, 44.8271, "Тбилиси"),
        new(40.4093, 49.8671, "Баку"),
        new(52.5200, 13.4050, "Берлин"),
        new(60.1699, 24.9384, "Хельсинки"),
        new(41.0082, 28.9784, "Стамбул"),
        new(25.2048, 55.2708, "Дубай"),
        new(51.5074, -0.1278, "Лондон"),
        new(48.8566, 2.3522, "Париж"),
        new(40.7128, -74.0060, "Нью-Йорк"),
    ];
    internal static Position? ReadWindows()
    {
        object? provider = null, report = null;
        try
        {
            provider = Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("E5B8E079-EE6D-4E33-A438-C87F2E959254"), true)!);
            var id = typeof(ILatLongReport).GUID;
            ((ILocation)provider!).GetReport(ref id, out report);
            var info = (ILatLongReport)report;
            info.GetTimestamp(out var t);
            var when = new DateTime(t.Year, t.Month, t.Day, t.Hour, t.Minute, t.Second, DateTimeKind.Utc);
            if ((DateTime.UtcNow - when).Duration() > TimeSpan.FromMinutes(30)) return null;
            info.GetErrorRadius(out double radius);
            if (!(radius is >= 0 and <= 100000)) return null;
            info.GetLatitude(out double latitude);
            info.GetLongitude(out double longitude);
            var point = new Position(Math.Round(latitude, 1), Math.Round(longitude, 1));
            return point.Valid ? point : null;
        }
        catch (Exception ex) when (ex is COMException or UnauthorizedAccessException or InvalidCastException
            or ArgumentException or System.Reflection.TargetInvocationException or PlatformNotSupportedException) { return null; }
        finally
        {
            if (report != null && Marshal.IsComObject(report)) Marshal.ReleaseComObject(report);
            if (provider != null && Marshal.IsComObject(provider)) Marshal.ReleaseComObject(provider);
        }
    }

    // Vtable order from Windows SDK locationapi.h, including inherited ILocationReport slots.
    [ComImport, Guid("AB2ECE69-56D9-4F28-B525-DE1B0EE44237"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ILocation
    {
        void RegisterForReport(IntPtr sink, ref Guid type, uint interval);
        void UnregisterForReport(ref Guid type);
        void GetReport(ref Guid type, [MarshalAs(UnmanagedType.IUnknown)] out object report);
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct SystemTime
    {
        internal ushort Year, Month, DayOfWeek, Day, Hour, Minute, Second, Milliseconds;
    }

    [ComImport, Guid("7FED806D-0EF8-4F07-80AC-36A0BEAE3134"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface ILatLongReport
    {
        void GetSensorID(out Guid id);
        void GetTimestamp(out SystemTime time);
        void GetValue(IntPtr key, IntPtr value);
        void GetLatitude(out double value);
        void GetLongitude(out double value);
        void GetErrorRadius(out double value);
    }
}
