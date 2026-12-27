using System;
using System.Collections.Generic;
using System.Collections.Specialized;
using System.Drawing;
using System.Drawing.Imaging;
using System.IO;
using System.IO.Compression;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using System.Windows.Forms;

// Never deserialize a peer's IDataObject or accept a destination path.
// The wire format contains compressed BGRA pixels or a flat list of named byte arrays.
static class ClipboardPayload {
    public const int Limit = 64 * 1024 * 1024;
    const int MaxFiles = 128;
    static readonly UTF8Encoding Utf8 = new UTF8Encoding(false, true);
    static readonly string Cache = Path.Combine(Path.GetTempPath(), "QuickDesk-Clipboard");
    static readonly Regex Reserved = new Regex(
        @"^(CON|PRN|AUX|NUL|CONIN\$|CONOUT\$|COM[0-9¹²³]|LPT[0-9¹²³]) *(\.|$)",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);

    static void Require(bool ok) {
        if (!ok) throw new InvalidDataException();
    }
    static void CheckName(string name, HashSet<string> seen) {
        Require(name.Length > 0 && name.Length <= 255 && name.Trim() == name &&
            !name.EndsWith(".") && name.IndexOfAny(Path.GetInvalidFileNameChars()) < 0 &&
            !Reserved.IsMatch(name) && seen.Add(name));
    }
    static int PixelBytes(int w, int h) {
        Require(w > 0 && h > 0 && w <= 16384 && h <= 16384 && (long)w * h <= Limit / 4);
        return w * h * 4;
    }

    public static MemoryStream Capture() {
        if (Clipboard.ContainsFileDropList()) return Files(Clipboard.GetFileDropList());
        if (!Clipboard.ContainsImage()) return null;
        using (var source = Clipboard.GetImage()) {
            Require(source != null);
            int w = source.Width, h = source.Height;
            PixelBytes(w, h);
            var stream = new MemoryStream();
            var writer = new BinaryWriter(stream);
            writer.Write((byte)'I');
            writer.Write(w);
            writer.Write(h);
            using (var image = new Bitmap(w, h, PixelFormat.Format32bppArgb)) {
                using (var g = Graphics.FromImage(image)) {
                    g.CompositingMode = System.Drawing.Drawing2D.CompositingMode.SourceCopy;
                    g.DrawImageUnscaled(source, 0, 0);
                }
                var pixels = image.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.ReadOnly, image.PixelFormat);
                try {
                    using (var output = new DeflateStream(stream, CompressionLevel.Fastest, true)) {
                        var row = new byte[w * 4];
                        for (int y = 0; y < h; y++) {
                            Marshal.Copy(IntPtr.Add(pixels.Scan0, y * pixels.Stride), row, 0, row.Length);
                            output.Write(row, 0, row.Length);
                        }
                    }
                } finally { image.UnlockBits(pixels); }
            }
            Require(stream.Length <= Limit);
            return stream;
        }
    }

    internal static MemoryStream Files(StringCollection paths) {
        Require(paths.Count > 0 && paths.Count <= MaxFiles);
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var stream = new MemoryStream();
        var writer = new BinaryWriter(stream, Utf8);
        writer.Write((byte)'F');
        writer.Write(paths.Count);
        foreach (string path in paths) {
            // Do not resolve UNC/device paths, alternate streams or links on behalf of a peer.
            Require(Regex.IsMatch(path, @"^[a-zA-Z]:\\") && path.IndexOf(':', 2) < 0 &&
                new DriveInfo(path.Substring(0, 1)).DriveType == DriveType.Fixed);
            var file = new FileInfo(path);
            Require(file.Exists && (file.Attributes & FileAttributes.ReparsePoint) == 0);
            for (var dir = file.Directory; dir != null; dir = dir.Parent)
                Require((dir.Attributes & FileAttributes.ReparsePoint) == 0);
            CheckName(file.Name, seen);
            byte[] name = Utf8.GetBytes(file.Name);
            writer.Write(name.Length);
            writer.Write(name);
            using (var input = file.Open(FileMode.Open, FileAccess.Read, FileShare.Read)) {
                Require(input.Length <= Limit - stream.Length - 4);
                writer.Write((int)input.Length);
                input.CopyTo(stream);
            }
        }
        return stream;
    }

    public static void Publish(MemoryStream stream, Func<bool> valid) {
        Require(stream.Length <= Limit);
        stream.Position = 0;
        var reader = new BinaryReader(stream, Utf8);
        byte kind = reader.ReadByte();
        if (kind == 'I') {
            int w = reader.ReadInt32(), h = reader.ReadInt32();
            PixelBytes(w, h);
            using (var image = new Bitmap(w, h, PixelFormat.Format32bppArgb))
            using (var input = new DeflateStream(stream, CompressionMode.Decompress, true)) {
                var pixels = image.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.WriteOnly, image.PixelFormat);
                try {
                    var row = new byte[w * 4];
                    for (int y = 0; y < h; y++) {
                        for (int offset = 0; offset < row.Length;) {
                            int n = input.Read(row, offset, row.Length - offset);
                            Require(n > 0);
                            offset += n;
                        }
                        Marshal.Copy(row, 0, IntPtr.Add(pixels.Scan0, y * pixels.Stride), row.Length);
                    }
                    Require(input.ReadByte() == -1);
                } finally { image.UnlockBits(pixels); }
                Require(valid());
                Clipboard.SetImage(image);
            }
            return;
        }

        Require(kind == 'F');
        int count = reader.ReadInt32();
        Require(count > 0 && count <= MaxFiles);
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        var items = new List<Tuple<string,int,int>>();
        for (int i = 0; i < count; i++) {
            int size = reader.ReadInt32();
            Require(size > 0 && size <= 1020);
            string name = Utf8.GetString(reader.ReadBytes(size));
            CheckName(name, seen);
            int length = reader.ReadInt32();
            Require(length >= 0 && length <= stream.Length - stream.Position);
            items.Add(Tuple.Create(name, (int)stream.Position, length));
            stream.Position += length;
        }
        Require(stream.Position == stream.Length);
        Directory.CreateDirectory(Cache);
        Require((File.GetAttributes(Cache) & FileAttributes.ReparsePoint) == 0);
        Prune();
        string folder = Path.Combine(Cache, Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(folder);
        var paths = new StringCollection();
        try {
            foreach (var item in items) {
                var path = Path.Combine(folder, item.Item1);
                using (var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None)) {
                    paths.Add(path);
                    output.Write(stream.GetBuffer(), item.Item2, item.Item3);
                }
            }
            Require(valid());
            Clipboard.SetFileDropList(paths);
        } catch {
            foreach (string path in paths) File.Delete(path);
            Directory.Delete(folder);
            throw;
        }
    }

    // Explorer may open these files long after Ctrl+C. Keep completed drops for a day.
    static void Prune() {
        foreach (var dir in new DirectoryInfo(Cache).GetDirectories()) {
            Guid id;
            try {
                if (!Guid.TryParseExact(dir.Name, "N", out id) ||
                    (dir.Attributes & FileAttributes.ReparsePoint) != 0 ||
                    dir.LastWriteTimeUtc > DateTime.UtcNow.AddDays(-1)) continue;
                foreach (var file in dir.GetFiles()) file.Delete();
                dir.Delete();
            } catch (IOException) {} catch (UnauthorizedAccessException) {}
        }
    }
}
