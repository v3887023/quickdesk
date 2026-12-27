using System;
using System.Globalization;
using System.IO;
using System.Windows.Forms;

// The legacy RDP virtual channel preserves packet order. Bound queued data so
// keyboard events and keepalives still get through during a multi-file copy.
sealed class ClipboardTransfer {
    const int Chunk = 30 * 1024;
    const int Window = 6;
    readonly Func<string, bool> send;
    readonly Action<string> status;
    readonly Action<string> failed;
    readonly Timer deadline = new Timer { Interval = 30000 };
    MemoryStream outgoing, incoming;
    string sending, receiving;
    int sent, acknowledged, expected;
    public bool Enabled;

    public ClipboardTransfer(Func<string, bool> send, Action<string> status, Action<string> failed) {
        this.send = send;
        this.status = status;
        this.failed = failed;
        deadline.Tick += delegate { failed("传输超时"); };
    }
    public void Cancel() {
        deadline.Stop();
        status("");
        outgoing = incoming = null;
        sending = receiving = null;
    }
    void Active(long position, long total) {
        deadline.Stop();
        deadline.Start();
        status("传输中 " + (100 * position / total) + "%");
    }
    public bool TrySend(string route) {
        if (!Enabled) return false;
        try {
            var payload = ClipboardPayload.Capture();
            if (payload == null) return false;
            Cancel();
            outgoing = payload;
            sending = route;
            sent = acknowledged = 0;
            Pump();
        } catch (Exception) {
            failed("复制失败，请检查文件类型、权限和大小");
        }
        return true;
    }
    void Pump() {
        while (sent < outgoing.Length && sent - acknowledged < Window * Chunk) {
            int n = Math.Min(Chunk, (int)outgoing.Length - sent);
            string packet = "D" + sending + sent + ":" + outgoing.Length + ":" +
                Convert.ToBase64String(outgoing.GetBuffer(), sent, n);
            sent += n;
            if (!send(packet)) throw new IOException();
        }
        Active(acknowledged, outgoing.Length);
    }
    public void Ack(string packet) {
        if (outgoing == null || !packet.StartsWith("A" + sending, StringComparison.Ordinal)) return;
        int offset;
        if (!Int32.TryParse(packet.Substring(1 + sending.Length), out offset) ||
            offset != Math.Min(acknowledged + Chunk, outgoing.Length) || offset > sent) return;
        acknowledged = offset;
        if (offset == outgoing.Length) { Cancel(); }
        else Pump();
    }

    public bool Accept(string route, string packet, Func<bool> valid) {
        if (!Enabled || !packet.StartsWith("D" + route, StringComparison.Ordinal)) return false;
        string[] fields = packet.Substring(1 + route.Length).Split(':');
        int offset, total;
        if (fields.Length != 3 || !Int32.TryParse(fields[0], NumberStyles.None, CultureInfo.InvariantCulture, out offset) ||
            !Int32.TryParse(fields[1], NumberStyles.None, CultureInfo.InvariantCulture, out total) ||
            total <= 0 || total > ClipboardPayload.Limit || offset >= total ||
            fields[2].Length > Chunk / 3 * 4) throw new InvalidDataException();
        byte[] bytes = Convert.FromBase64String(fields[2]);
        if (bytes.Length != Math.Min(Chunk, total - offset)) throw new InvalidDataException();
        if (offset == 0) {
            Cancel();
            receiving = route;
            expected = total;
            incoming = new MemoryStream();
        }
        if (incoming == null || route != receiving || total != expected || incoming.Length != offset || !valid())
            throw new InvalidDataException();
        incoming.Write(bytes, 0, bytes.Length);
        long next = incoming.Length;
        bool complete = next == total;
        if (complete) {
            ClipboardPayload.Publish(incoming, valid);
            Cancel();
        } else Active(next, total);
        if (!send("A" + route + next)) throw new IOException();
        return complete;
    }
}
