using System;
using System.Runtime.InteropServices;
using System.Windows.Forms;

// RDPViewer owns a child HWND on a separate UI thread. A WinForms message
// filter on the outer form never sees that queue. Only attach to that one
// thread, in this process, while the negotiated viewer has keyboard focus.
sealed class ViewerKeys : IDisposable {
    readonly Form form;
    readonly IntPtr root;
    readonly Action<char> text;
    readonly Action<bool> clipboard;
    readonly Timer poll = new Timer { Interval=150 };
    readonly GetMessageProc callback;
    IntPtr handle;
    uint thread;

    bool copy, paste;

    public ViewerKeys(Form form, Action<char> text, Action<bool> clipboard) {
        this.form = form;
        root = form.Handle;
        this.text = text;
        this.clipboard = clipboard;
        callback = OnMessage;
        poll.Tick += Attach;
        poll.Start();
        Attach(null, EventArgs.Empty);
    }
    public bool Focused {
        get { return GetAncestor(GetForegroundWindow(), 2) == root; }
    }
    void Attach(object sender, EventArgs e) {
        if (!Focused) return;
        IntPtr focus = GetFocus();
        if (!IsChild(root,focus)) return;
        uint process;
        uint id = GetWindowThreadProcessId(focus,out process);
        if (id == 0 || id == thread || process != GetCurrentProcessId()) return;
        Detach();
        handle = SetWindowsHookEx(3, callback, IntPtr.Zero, id); // WH_GETMESSAGE
        if (handle != IntPtr.Zero) thread = id;
    }
    void Detach() {
        if (handle != IntPtr.Zero) UnhookWindowsHookEx(handle);
        handle = IntPtr.Zero;
        thread = 0;

        copy = paste = false;
    }
    public void Dispose() {
        poll.Dispose();
        Detach();
    }
    IntPtr OnMessage(int code, IntPtr removed, IntPtr address) {
        if (code == 0 && removed == (IntPtr)1 && Focused) {
            var msg = (NativeMessage)Marshal.PtrToStructure(address,typeof(NativeMessage));
            try {
                if (IsChild(root,msg.window) && msg.window == GetFocus() && Filter(ref msg))
                    Marshal.WriteInt32(address, IntPtr.Size, 0); // WM_NULL
            } catch (InvalidOperationException) {} // The viewer is closing.
        }
        return CallNextHookEx(IntPtr.Zero,code,removed,address);
    }
    bool Filter(ref NativeMessage msg) {
        int key = unchecked((int)msg.w.ToInt64());
        if (msg.id != 0x100 && msg.id != 0x101) return false;
        bool down = msg.id == 0x100;
        // For VK_PACKET only, the full high word is the UTF-16 code unit.
        if (key == 0xe7) {
            if (down) form.BeginInvoke(text, unchecked((char)(msg.l.ToInt64() >> 16)));
            return true;
        }
        if (key != 'C' && key != 'V') return false;
        if (down && Control.ModifierKeys != Keys.Control) return false;
        bool consumed = key == 'C' ? copy : paste;
        if (key == 'C') copy = down;
        else paste = down;
        if (down && !consumed) form.BeginInvoke(clipboard,key == 'C');
        return down || consumed;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct NativeMessage { public IntPtr window; public int id; public IntPtr w,l; public uint time; public int x,y,priv; }
    delegate IntPtr GetMessageProc(int code, IntPtr removed, IntPtr address);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr window,int mode);
    [DllImport("user32.dll")] static extern IntPtr GetFocus();
    [DllImport("user32.dll")] static extern bool IsChild(IntPtr parent, IntPtr window);
    [DllImport("kernel32.dll")] static extern uint GetCurrentProcessId();
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window,out uint process);
    [DllImport("user32.dll")] static extern IntPtr SetWindowsHookEx(int kind, GetMessageProc proc, IntPtr module, uint thread);
    [DllImport("user32.dll")] static extern bool UnhookWindowsHookEx(IntPtr hook);
    [DllImport("user32.dll")] static extern IntPtr CallNextHookEx(IntPtr hook,int code,IntPtr w,IntPtr l);
}
