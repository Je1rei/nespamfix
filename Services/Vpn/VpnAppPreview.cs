using System.IO;
using System.Windows.Media;
using System.Windows.Media.Imaging;

namespace NetFix.Services.Vpn;

// Presentation only. Never feed historical helpers to routing or process termination.
internal sealed record VpnAppPreview(string Label, byte[]? IconPng, string[] Helpers)
{
    internal static VpnAppPreview Capture(string label, ImageSource? icon,
        IEnumerable<string> helpers, VpnAppPreview? previous)
    {
        byte[]? png = previous?.IconPng;
        if (png is null && icon is BitmapSource bitmap)
        {
            try
            {
                using var buffer = new MemoryStream();
                var encoder = new PngBitmapEncoder();
                encoder.Frames.Add(BitmapFrame.Create(bitmap));
                encoder.Save(buffer);
                if (buffer.Length <= 65536) png = buffer.ToArray();
            }
            catch (Exception ex) when (ex is not OutOfMemoryException) { /* Optional icon. */ }
        }
        var names = helpers.Concat(previous?.Helpers ?? []).Distinct(StringComparer.OrdinalIgnoreCase)
            .Take(64).ToArray();
        return new(label, png, names);
    }

    internal ImageSource? RestoreIcon()
    {
        if (IconPng is not { Length: > 0 and <= 65536 }) return null;
        try
        {
            using var buffer = new MemoryStream(IconPng, writable: false);
            var image = new BitmapImage();
            image.BeginInit();
            image.CacheOption = BitmapCacheOption.OnLoad;
            image.DecodePixelWidth = 32;
            image.StreamSource = buffer;
            image.EndInit();
            image.Freeze();
            return image;
        }
        catch (Exception ex) when (ex is not OutOfMemoryException) { return null; }
    }
}
