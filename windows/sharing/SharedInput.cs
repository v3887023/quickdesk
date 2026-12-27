using System;
using System.Runtime.InteropServices;
using System.Windows.Forms;
using RDPCOMAPILib;

// Private to the single approved attendee. Clipboard data is exchanged only
// on a user gesture, never when a background application changes the clipboard.
sealed class SharedInput {
    const string Name = "qdtext1";
    const int Limit = 65536;
    readonly IRDPSRAPIVirtualChannel channel;
    readonly Form viewer;
    readonly ClipboardTransfer transfer;
    IntPtr pasteWindow;
    uint pasteSequence;
    string pasteRoute;
    int peer;
    bool ready;
    ViewerKeys keys;
    int request;
    string pending;
    readonly Timer timeout = new Timer { Interval = 2500 };
    // Screen sharing has its own relay connection, independent of QuickRDP.
    readonly Timer keepalive = new Timer { Interval = 15000 };
    readonly Timer copied = new Timer { Interval = 40 };
    uint sequence;
    int attempts;
    bool pasteAfterCopy;
    IntPtr copyWindow;

    SharedInput(IRDPSRAPIVirtualChannelManager manager, Form form) {
        viewer = form;
        transfer = new ClipboardTransfer(Send, Status, FailTransfer);
        channel = manager.CreateVirtualChannel(Name, CHANNEL_PRIORITY.CHANNEL_PRIORITY_HI,
            (uint)CHANNEL_FLAGS.CHANNEL_FLAGS_LEGACY);
        timeout.Tick += delegate { pending = null; pasteAfterCopy = false; timeout.Stop(); };
        copied.Tick += CheckCopy;
        keepalive.Tick += delegate { Send("K"); };
    }
    public static void Host(RDPSession session) {
        try {
            var input = new SharedInput(session.VirtualChannelManager, null);
            session.OnAttendeeConnected += delegate(object obj) {
                var attendee = (IRDPSRAPIAttendee)obj;
                if (attendee.ControlLevel != CTRL_LEVEL.CTRL_LEVEL_INTERACTIVE) return;
                input.peer = attendee.Id;
                try {
                    input.channel.SetAccess(input.peer, CHANNEL_ACCESS_ENUM.CHANNEL_ACCESS_ENUM_SENDRECEIVE);
                    input.ready = true;
                    input.Send("H");
                    input.Send("B1");
                } catch (COMException) {}
            };
            session.OnChannelDataReceived += input.Receive;
            session.OnAttendeeDisconnected += delegate { input.Stop(); };
        } catch (COMException) {} // Legacy Windows builds can still share the screen.
    }
    public static void View(RDPViewer api, Form form) {
        try {
            var input = new SharedInput(api.VirtualChannelManager, form);
            api.OnChannelDataReceived += input.Receive;
            api.OnConnectionEstablished += delegate { input.Send("H"); };

            form.FormClosed += delegate {
                if (input.keys != null) input.keys.Dispose();
                input.Stop();
            };
        } catch (COMException) {}
    }
    void Stop() {
        transfer.Cancel();
        ready = false;
        timeout.Stop();
        keepalive.Dispose();
        copied.Stop();
    }
    void FailTransfer(string message) {
        transfer.Cancel();
        pending = pasteRoute = null;
        pasteAfterCopy = false;
        timeout.Stop();
        copied.Stop();
        if (viewer == null) Send("E1");
        else Status(message);
    }
    void Status(string message) {
        if (viewer != null && !viewer.IsDisposed)
            viewer.Text = "QuickDesk · 加入现有会话" + (message.Length == 0 ? "" : " · " + message);
    }
    bool Send(string data) {
        try { channel.SendData(data, peer, 0); return true; }
        catch (COMException) { return false; }
    }
    void Receive(object source, int sender, string data) {
        if (sender != peer || String.IsNullOrEmpty(data) || data.Length > Limit + 16 ||
            ((IRDPSRAPIVirtualChannel)source).Name != Name) return;
        if (data == "B1") { transfer.Enabled = true; return; }
        if (transfer.Enabled && (data[0] == 'D' || data[0] == 'A')) {
            if (viewer == null && !ready) return;
            try {
                if (data[0] == 'A') transfer.Ack(data);
                else ReceivePayload(data);
            } catch (Exception) {
                FailTransfer("传输已取消或数据无效");
            }
            return;
        }
        if (viewer != null) {
            if (data == "E1") {
                FailTransfer("传输失败，请检查文件类型、权限和大小");
                return;
            }
            if (data == "H" && keys == null) {
                keys = new ViewerKeys(viewer, delegate(char c) { Send("U" + c); }, Shortcut);
                keepalive.Start();
                Send("B1");
            }
            else if (pending != null && data.StartsWith(pending, StringComparison.Ordinal)) {
                string text = data.Substring(pending.Length);
                pending = null;
                timeout.Stop();
                if (keys != null && keys.Focused && sequence == GetClipboardSequenceNumber() &&
                    SetText(text) && pasteAfterCopy) Send("P" + text);
                pasteAfterCopy = false;
            }
            return;
        }
        if (!ready || data == "K") return;
        if (data == "H") { Send("H"); Send("B1"); }
        else if (data[0] == 'U' && data.Length == 2) Type(data[1], true);
        else if (data[0] == 'P' && SetText(data.Substring(1))) Type('V', false);
        else if (data[0] == 'C' && data.Length <= 12 && data.EndsWith(":")) {
            transfer.Cancel();
            pasteRoute = null;
            copyWindow = GetForegroundWindow();
            sequence = GetClipboardSequenceNumber();
            pending = data;
            attempts = 25;
            Type('C', false);
            copied.Start();
        }
    }
    void ReceivePayload(string data) {
        if (viewer != null) {
            if (pending == null || !data.StartsWith("D" + pending, StringComparison.Ordinal)) return;
            timeout.Stop();
            if (transfer.Accept(pending, data, delegate { return sequence == GetClipboardSequenceNumber(); })) {
                pending = null;
                if (pasteAfterCopy && keys != null && keys.Focused)
                    transfer.TrySend("P" + (++request) + ":");
                pasteAfterCopy = false;
            }
        } else {
            int end = data.IndexOf(':');
            int id;
            if (end < 3 || end > 12 || data[1] != 'P' || !Int32.TryParse(data.Substring(2, end - 2), out id)) return;
            string route = data.Substring(1, end);
            if (data.StartsWith("D" + route + "0:", StringComparison.Ordinal)) {
                pasteWindow = GetForegroundWindow();
                pasteSequence = GetClipboardSequenceNumber();
                pasteRoute = route;
                copied.Stop();
            }
            if (pasteRoute != route) return;
            if (transfer.Accept(route, data, delegate {
                return pasteWindow != IntPtr.Zero && pasteWindow == GetForegroundWindow() &&
                    pasteSequence == GetClipboardSequenceNumber();
            })) {
                pasteRoute = null;
                if (pasteWindow == GetForegroundWindow()) Type('V', false);
            }
        }
    }
    void CheckCopy(object sender, EventArgs e) {
        if (GetForegroundWindow() != copyWindow || --attempts <= 0) {
            copied.Stop();
            return;
        }
        if (GetClipboardSequenceNumber() == sequence) return;
        copied.Stop();
        if (transfer.TrySend(pending)) return;
        string text = ReadText();
        if (text != null) Send(pending + text);
    }
    static string ReadText() {
        try {
            string text = Clipboard.GetText();
            return text.Length > 0 && text.Length <= Limit ? text : null;
        } catch (ExternalException) { return null; }
    }
    static bool SetText(string text) {
        if (text.Length == 0 || text.Length > Limit || text.IndexOf('\0') >= 0) return false;
        try { Clipboard.SetText(text); return true; }
        catch (ExternalException) { return false; }
    }
    void Shortcut(bool copy) {
        if (keys == null || !keys.Focused) return;
        if (!copy) {
            // Ctrl+V immediately after Ctrl+C must not paste the previous clipboard.
            if (pending != null && sequence == GetClipboardSequenceNumber()) {
                pasteAfterCopy = true;
                return;
            }
            pending = null;
            transfer.Cancel();
            if (transfer.TrySend("P" + (++request) + ":")) return;
            string text = ReadText();
            if (text != null) Send("P" + text);
        } else {
            transfer.Cancel();
            pasteAfterCopy = false;
            sequence = GetClipboardSequenceNumber();
            pending = "C" + (++request).ToString() + ":";
            timeout.Stop();
            timeout.Start();
            Send(pending);
        }
    }
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern uint GetClipboardSequenceNumber();
    [StructLayout(LayoutKind.Explicit, Size=40)]
    struct Input {
        [FieldOffset(0)] public uint type;
        [FieldOffset(8)] public ushort key;
        [FieldOffset(10)] public ushort scan;
        [FieldOffset(12)] public uint flags;
    }
    [DllImport("user32.dll")] static extern uint SendInput(uint count, Input[] inputs, int size);
    static void Type(char value, bool unicode) {
        var down = new Input { type=1 };
        if (unicode) { down.scan=value; down.flags=4; }
        else down.key=value;
        var up = down;
        up.flags |= 2;
        var ctrl = new Input { type=1, key=17 };
        var release = ctrl;
        release.flags=2;
        var keys = unicode ? new[] { down, up } : new[] { ctrl, down, up, release };
        SendInput((uint)keys.Length, keys, Marshal.SizeOf(typeof(Input)));
    }
}
