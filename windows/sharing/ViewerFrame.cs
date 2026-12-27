using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;
using System.Windows.Forms;

// Keep the ActiveX viewer in its WinForms HWND. Only the window frame is drawn here.
sealed class ViewerFrame : Form {
    const int WmCalculateFrame = 0x0083;
    const int WmHitTest = 0x0084;
    const int WmMinMaxInfo = 0x0024;
    const int WmDpiChanged = 0x02e0;
    const int WmSystemCommand = 0x0112;
    const int WmCaptionDoubleClick = 0x00a3;
    const int ScMaximize = 0xf030, ScRestore = 0xf120;
    const int HeaderHeight = 46;
    const int ButtonWidth = 46;

    enum Hit { Client = 1, Caption = 2, Left = 10, Right, Top, TopLeft, TopRight, Bottom, BottomLeft, BottomRight }
    enum CaptionAction { Minimize, Maximize, Close }

    readonly string device;
    readonly Color chrome, surface, line, text, secondary, hover, closeHover, closeText, live;
    readonly CaptionButton minimize, maximize, close;
    Font titleFont, statusFont;
    int dpi = 96;
    Rectangle normalBounds;
    bool connected;
    string status = "";

    public ViewerFrame(string device, string theme) {
        this.device = String.IsNullOrWhiteSpace(device) ? "共享桌面" : device;
        Text = "QuickDesk · 加入现有会话 · " + this.device;
        StartPosition = FormStartPosition.CenterScreen;
        AutoScaleMode = AutoScaleMode.None;
        Size = new Size(1080, 806);
        SetStyle(ControlStyles.ResizeRedraw | ControlStyles.OptimizedDoubleBuffer, true);
        bool dark = SharingChrome.IsDark(theme);
        bool contrast = SystemInformation.HighContrast;
        // Workspace titlebar and window button tokens from ui/src/styles/shell.css.
        chrome = contrast ? SystemColors.Window : Shade(dark, 0x19191b, 0xffffff);
        surface = contrast ? SystemColors.Control : Shade(dark, 0x1e1e20, 0xf2f3f6);
        line = contrast ? SystemColors.WindowText : Shade(dark, 0x2b2b2f, 0xececef);
        text = contrast ? SystemColors.WindowText : Shade(dark, 0xf2f2f3, 0x111318);
        secondary = contrast ? SystemColors.WindowText : Shade(dark, 0xa1a1a8, 0x525866);
        hover = contrast ? SystemColors.Highlight : Shade(dark, 0x262629, 0xf2f3f6);
        closeHover = contrast ? SystemColors.Highlight : Shade(dark, 0x3a2028, 0xfef2f2);
        closeText = contrast ? SystemColors.HighlightText : Shade(dark, 0xf87171, 0xdc2626);
        live = contrast ? SystemColors.WindowText : Shade(dark, 0x22c55e, 0x22c55e);
        BackColor = chrome;

        minimize = new CaptionButton(this, CaptionAction.Minimize, "最小化");
        maximize = new CaptionButton(this, CaptionAction.Maximize, "最大化");
        close = new CaptionButton(this, CaptionAction.Close, "关闭窗口");
        minimize.Click += delegate { WindowState = FormWindowState.Minimized; };
        maximize.Click += delegate { ToggleMaximize(); };
        close.Click += delegate { Close(); };
        Controls.AddRange(new Control[] { minimize, maximize, close });
        SetDpi(96);
    }

    public static void EnableDpiScaling() {
        SetProcessDpiAwarenessContext(new IntPtr(-4)); // Per-monitor v2, for the viewer process only.
    }

    public void SetConnected() { connected = true; Invalidate(); }
    public void SetStatus(string value) { status = value; Invalidate(); }

    void ToggleMaximize() {
        if (WindowState == FormWindowState.Maximized) {
            Rectangle restore = normalBounds;
            normalBounds = Rectangle.Empty;
            WindowState = FormWindowState.Normal;
            if (!restore.IsEmpty) Bounds = restore;
        } else {
            normalBounds = Bounds;
            WindowState = FormWindowState.Maximized;
        }
    }

    int Scale(int value) { return (value * dpi + 48) / 96; }
    static Color Shade(bool dark, int darkRgb, int lightRgb) {
        return Color.FromArgb(unchecked((int)0xff000000) | (dark ? darkRgb : lightRgb));
    }

    protected override void OnHandleCreated(EventArgs e) {
        base.OnHandleCreated(e);
        SetDpi((int)GetDpiForWindow(Handle));
    }

    void SetDpi(int value) {
        dpi = value > 0 ? value : 96;
        if (titleFont != null) titleFont.Dispose();
        if (statusFont != null) statusFont.Dispose();
        titleFont = new Font("Segoe UI", Scale(13), FontStyle.Bold, GraphicsUnit.Pixel);
        statusFont = new Font("Segoe UI", Scale(12), FontStyle.Regular, GraphicsUnit.Pixel);
        MinimumSize = new Size(Scale(480), Scale(320));
        LayoutHeader();
    }

    protected override void OnResize(EventArgs e) {
        base.OnResize(e);
        LayoutHeader();
    }

    void LayoutHeader() {
        if (close == null) return;
        int edge = WindowState == FormWindowState.Maximized ? 0 : Scale(5);
        int height = Scale(HeaderHeight);
        int width = Scale(ButtonWidth);
        Padding = new Padding(edge, height, edge, edge);
        close.Bounds = new Rectangle(ClientSize.Width - edge - width, edge, width, height - edge);
        maximize.Bounds = new Rectangle(close.Left - width, edge, width, height - edge);
        minimize.Bounds = new Rectangle(maximize.Left - width, edge, width, height - edge);
        string maximizeLabel = WindowState == FormWindowState.Maximized ? "还原" : "最大化";
        maximize.AccessibleName = maximize.Text = maximizeLabel;
        maximize.Invalidate();
        Invalidate();
    }

    protected override void OnPaint(PaintEventArgs e) {
        base.OnPaint(e);
        if (titleFont == null || close == null) return;
        var g = e.Graphics;
        int h = Scale(HeaderHeight);
        using (var border = new SolidBrush(line)) g.FillRectangle(border, 0, h - 1, Width, 1);
        int gap = Scale(10);
        var proposed = TextRenderer.MeasureText(device, titleFont);
        int badgeWidth = Math.Min(Scale(268), Math.Min(minimize.Left - gap, proposed.Width + Scale(36)));
        if (badgeWidth <= Scale(36)) return;
        var badge = new Rectangle(gap, (h - Scale(28)) / 2, badgeWidth, Scale(28));
        g.SmoothingMode = SmoothingMode.AntiAlias;
        int arc = Scale(14);
        using (var shape = new GraphicsPath())
        using (var fill = new SolidBrush(surface)) {
            shape.AddArc(badge.Left, badge.Top, arc, arc, 180, 90);
            shape.AddArc(badge.Right - arc, badge.Top, arc, arc, 270, 90);
            shape.AddArc(badge.Right - arc, badge.Bottom - arc, arc, arc, 0, 90);
            shape.AddArc(badge.Left, badge.Bottom - arc, arc, arc, 90, 90);
            shape.CloseFigure();
            g.FillPath(fill, shape);
        }
        using (var dot = new SolidBrush(connected ? live : secondary))
            g.FillEllipse(dot, badge.Left + gap, (h - Scale(6)) / 2, Scale(6), Scale(6));
        const TextFormatFlags flags = TextFormatFlags.EndEllipsis | TextFormatFlags.SingleLine | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPrefix;
        TextRenderer.DrawText(g, device, titleFont, new Rectangle(badge.Left + Scale(23), 0, badge.Width - Scale(29), h), text, flags);
        int statusLeft = badge.Right + gap;
        if (minimize.Left > statusLeft)
            TextRenderer.DrawText(g, status.Length == 0 ? "同屏" : status, statusFont,
                new Rectangle(statusLeft, 0, minimize.Left - statusLeft, h), secondary, flags);
    }

    Hit HitTest(Point p) {
        int edge = Scale(5);
        if (WindowState != FormWindowState.Maximized) {
            bool left = p.X < edge, right = p.X >= ClientSize.Width - edge;
            if (p.Y < edge) return left ? Hit.TopLeft : right ? Hit.TopRight : Hit.Top;
            if (p.Y >= ClientSize.Height - edge) return left ? Hit.BottomLeft : right ? Hit.BottomRight : Hit.Bottom;
            if (left || right) return left ? Hit.Left : Hit.Right;
        }
        return p.Y < Scale(HeaderHeight) && p.X < minimize.Left ? Hit.Caption : Hit.Client;
    }

    protected override void WndProc(ref Message message) {
        switch (message.Msg) {
        case WmCaptionDoubleClick:
            if (message.WParam.ToInt32() == (int)Hit.Caption) {
                ToggleMaximize();
                message.Result = IntPtr.Zero;
                return;
            }
            break;
        case WmSystemCommand:
            int command = message.WParam.ToInt32() & 0xfff0;
            if (command == ScMaximize && WindowState == FormWindowState.Normal) normalBounds = Bounds;
            if (command == ScRestore && WindowState == FormWindowState.Maximized && !normalBounds.IsEmpty) {
                Rectangle restore = normalBounds;
                normalBounds = Rectangle.Empty;
                base.WndProc(ref message);
                // WinForms' default restore calculation assumes a system caption.
                Bounds = restore;
                return;
            }
            break;
        case WmCalculateFrame:
            if (IsZoomed(message.HWnd)) {
                // Windows can keep the invisible resize border outside the work area.
                // Bring the actual header and viewer back inside it when maximized.
                var bounds = (NativeRect)Marshal.PtrToStructure(message.LParam, typeof(NativeRect));
                var proposed = Rectangle.FromLTRB(bounds.Left, bounds.Top, bounds.Right, bounds.Bottom);
                var visible = Rectangle.Intersect(proposed, Screen.FromRectangle(proposed).WorkingArea);
                if (!visible.IsEmpty) {
                    bounds = new NativeRect { Left = visible.Left, Top = visible.Top, Right = visible.Right, Bottom = visible.Bottom };
                    Marshal.StructureToPtr(bounds, message.LParam, false);
                }
            }
            message.Result = IntPtr.Zero;
            return;
        case WmHitTest:
            if (minimize != null) {
                long value = message.LParam.ToInt64();
                message.Result = (IntPtr)(int)HitTest(PointToClient(new Point(unchecked((short)value), unchecked((short)(value >> 16)))));
                return;
            }
            break;
        case WmMinMaxInfo:
            base.WndProc(ref message);
            var limits = (MinMaxInfo)Marshal.PtrToStructure(message.LParam, typeof(MinMaxInfo));
            var screen = Screen.FromHandle(message.HWnd);
            var area = screen.WorkingArea;
            limits.MaxPosition = new Point(area.X - screen.Bounds.X, area.Y - screen.Bounds.Y);
            limits.MaxSize = area.Size;
            Marshal.StructureToPtr(limits, message.LParam, false);
            return;
        case WmDpiChanged:
            var r = (NativeRect)Marshal.PtrToStructure(message.LParam, typeof(NativeRect));
            SetDpi((int)(message.WParam.ToInt64() & 0xffff));
            Bounds = Rectangle.FromLTRB(r.Left, r.Top, r.Right, r.Bottom);
            return;
        }
        base.WndProc(ref message);
    }

    protected override void Dispose(bool disposing) {
        if (disposing) {
            if (titleFont != null) titleFont.Dispose();
            if (statusFont != null) statusFont.Dispose();
        }
        base.Dispose(disposing);
    }

    sealed class CaptionButton : Button {
        readonly ViewerFrame frame;
        readonly CaptionAction action;
        public CaptionButton(ViewerFrame frame, CaptionAction action, string label) {
            this.frame = frame;
            this.action = action;
            AccessibleName = Text = label;
            SetStyle(ControlStyles.UserPaint | ControlStyles.OptimizedDoubleBuffer, true);
        }
        protected override void OnMouseEnter(EventArgs e) { base.OnMouseEnter(e); Invalidate(); }
        protected override void OnMouseLeave(EventArgs e) { base.OnMouseLeave(e); Invalidate(); }
        protected override void OnPaint(PaintEventArgs e) {
            bool over = ClientRectangle.Contains(PointToClient(MousePosition));
            var color = over ? (action == CaptionAction.Close ? frame.closeText : SystemInformation.HighContrast ? SystemColors.HighlightText : frame.text) : frame.secondary;
            e.Graphics.Clear(over ? (action == CaptionAction.Close ? frame.closeHover : frame.hover) : frame.chrome);
            int x = Width / 2, y = Height / 2;
            int n = frame.Scale(action == CaptionAction.Maximize ? 5 : 6);
            using (var pen = new Pen(color, Math.Max(1, frame.dpi / 96f))) {
                if (action == CaptionAction.Minimize) e.Graphics.DrawLine(pen, x - n, y, x + n, y);
                else if (action == CaptionAction.Close) {
                    e.Graphics.DrawLine(pen, x - n, y - n, x + n, y + n);
                    e.Graphics.DrawLine(pen, x + n, y - n, x - n, y + n);
                } else if (frame.WindowState == FormWindowState.Maximized) {
                    int offset = frame.Scale(2);
                    e.Graphics.DrawLines(pen, new[] {new Point(x-n+offset,y-n),new Point(x+n,y-n),new Point(x+n,y+n-offset)});
                    e.Graphics.DrawRectangle(pen, x - n, y - n + offset, n * 2 - offset, n * 2 - offset);
                } else e.Graphics.DrawRectangle(pen, x - n, y - n, n * 2, n * 2);
            }
            if (Focused && ShowFocusCues) ControlPaint.DrawFocusRectangle(e.Graphics, Rectangle.Inflate(ClientRectangle, -3, -3));
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    struct NativeRect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)]
    struct MinMaxInfo {
        public Point Reserved;
        public Size MaxSize;
        public Point MaxPosition;
        public Size MinTrackSize, MaxTrackSize;
    }
    [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] static extern bool IsZoomed(IntPtr window);
}
