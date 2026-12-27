// Negative cases run without reading or publishing the user's clipboard.
using System;
using System.IO;
using System.Text;

static class ClipboardTests {
    static int checkedCases;

    static void Reject(Action action) {
        try { action(); }
        catch (InvalidDataException) { checkedCases++; return; }
        catch (EndOfStreamException) { checkedCases++; return; }
        throw new Exception("Invalid payload accepted");
    }
    static bool UnexpectedWrite() {
        throw new Exception("Malformed data reached the clipboard");
    }
    static void Files(params string[] names) {
        var stream = new MemoryStream();
        var writer = new BinaryWriter(stream);
        writer.Write((byte)'F');
        writer.Write(names.Length);
        foreach (var name in names) {
            var bytes = Encoding.UTF8.GetBytes(name);
            writer.Write(bytes.Length);
            writer.Write(bytes);
            writer.Write(0);
        }
        ClipboardPayload.Publish(stream, UnexpectedWrite);
    }
    [STAThread]
    static void Main() {
        foreach (var name in new[] { "", "..", "a.", "a ", @"..\file", "a/b", @"C:\test", "a:b", "NUL.txt", "COM1", "Lpt².exe" }) {
            Reject(delegate { Files(name); });
        }
        Reject(delegate { Files("A.bin", "a.BIN"); });
        Reject(delegate { Files(); });
        Reject(delegate { Files(new string('x', 256)); });
        Reject(delegate {
            var stream = new MemoryStream();
            var writer = new BinaryWriter(stream);
            writer.Write((byte)'I');
            writer.Write(16384);
            writer.Write(16384);
            ClipboardPayload.Publish(stream, UnexpectedWrite);
        });
        var transfer = new ClipboardTransfer(delegate { return true; }, delegate {}, delegate {});
        transfer.Enabled = true;
        foreach (var packet in new[] { "DP1:1:2:AA==", "DP1:0:67108865:AA==", "DP1:0:8:AA==", "DP1:0:0:" }) {
            Reject(delegate { transfer.Accept("P1:", packet, UnexpectedWrite); });
        }
        string chunk = "DP1:0:30721:" + Convert.ToBase64String(new byte[30720]);
        if (transfer.Accept("P1:", chunk, delegate { return true; }))
            throw new Exception("Incomplete file published");
        transfer.Cancel();
        Reject(delegate { transfer.Accept("P1:", "DP1:30720:30721:AA==", UnexpectedWrite); });
        Reject(delegate { transfer.Accept("P1:", chunk, delegate { return false; }); });
        transfer.Cancel();
        Console.WriteLine("Clipboard validation passed: " + checkedCases);
    }
}
