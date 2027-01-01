using System.Runtime.InteropServices.WindowsRuntime;
using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media.Imaging;
using Windows.ApplicationModel.DataTransfer;

namespace RustyPreview;

public sealed partial class MainWindow
{
    private StackPanel BrowserInvitation(JsonElement card)
    {
        string url = Label(card, "url"), fingerprint = Label(card, "fingerprint");
        string modules = Label(card, "modules");
        int size = card.GetProperty("size").GetInt32();
        if (size is < 21 or > 177 || modules.Length != size * size || fingerprint.Length != 64)
            throw new InvalidDataException("Relay could not display this invitation.");

        // Keep a four-module white quiet zone even in dark mode.
        int side = (size + 8) * 6;
        var bitmap = new WriteableBitmap(side, side);
        var pixels = new byte[side * side * 4];
        Array.Fill(pixels, (byte)255);
        for (int i = 0; i < modules.Length; i++)
        {
            if (modules[i] != '1') continue;
            int x = (4 + i % size) * 6, y = (4 + i / size) * 6;
            for (int dy = 0; dy < 6; dy++)
            for (int dx = 0; dx < 6; dx++)
                Array.Clear(pixels, ((y + dy) * side + x + dx) * 4, 3);
        }
        using (var stream = bitmap.PixelBuffer.AsStream()) stream.Write(pixels);
        bitmap.Invalidate();
        var image = new Image { Source = bitmap, Width = side / 1.5, Height = side / 1.5 };
        AutomationProperties.SetName(image, "Scan to open this private one-use Relay invitation");
        var copy = ActionButton("Copy private link", () =>
        {
            var data = new DataPackage();
            data.SetText(url);
            if (!Clipboard.SetContentWithOptions(data, new ClipboardContentOptions
                { IsAllowedInHistory = false, IsRoamable = false }))
                throw new InvalidOperationException("Could not copy the link. Scan the QR code instead.");
            Notify("Private link copied. Share it only with the intended device.");
            return Task.CompletedTask;
        });
        copy.HorizontalAlignment = HorizontalAlignment.Center;
        var verify = new Expander
        {
            Header = "Verify the temporary certificate",
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            Content = RelayStack(RelayNote("Compare SHA-256 in the browser's certificate details. If unavailable or different, stop."),
                RelayText(string.Join(" ", Enumerable.Range(0, 32).Select(i => fingerprint.Substring(i * 2, 2)))))
        };
        return RelayStack(image, copy, verify);
    }
}
