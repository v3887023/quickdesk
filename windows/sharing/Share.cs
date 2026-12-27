using System;
using System.Drawing;
using System.Text;
using System.Windows.Forms;
using System.Xml;
using RDPCOMAPILib;

// The parent owns the authenticated connection. Nothing is written to disk.
static class Share {
    static readonly UTF8Encoding Utf8 = new UTF8Encoding(false);
    [STAThread] static void Main(string[] args) {
        Application.EnableVisualStyles();
        Application.SetCompatibleTextRenderingDefault(false);
        try {
            if (args.Length == 2 && args[0] == "session") {
                using (var channel = new SessionChannel(args[1])) {
                    try { Host(channel); }
                    catch (Exception) { Console.WriteLine("ERROR"); }
                }
                return;
            }
            Console.SetIn(new System.IO.StreamReader(Console.OpenStandardInput(), Utf8));
            Console.SetOut(new System.IO.StreamWriter(Console.OpenStandardOutput(), Utf8) { AutoFlush = true });
            WatchParent();
            if (args.Length == 1 && args[0] == "host") Host();
            else if (args.Length == 1 && args[0] == "view") View();
        } catch (Exception ex) {
            Console.WriteLine("ERROR " + ex.HResult.ToString("X8"));
        }
    }
    static void WatchParent() {
        // Do not leave a sharing window running after a QuickDesk crash.
        var parent = System.Diagnostics.Process.GetProcessById(Int32.Parse(Console.ReadLine()));
        new System.Threading.Thread(delegate() {
            parent.WaitForExit();
            Environment.Exit(0);
        }) { IsBackground = true }.Start();
    }
    static XmlDocument Parse(string xml) {
        var doc = new XmlDocument { XmlResolver = null };
        var opts = new XmlReaderSettings { DtdProcessing = DtdProcessing.Prohibit, MaxCharactersInDocument = 32768 };
        using (var reader = XmlReader.Create(new System.IO.StringReader(xml), opts)) doc.Load(reader);
        return doc;
    }
    static bool Ask(string client) {
        using (var form = new Form { Text = "QuickDesk · 加入现有会话", TopMost = true,
            StartPosition = FormStartPosition.CenterScreen, FormBorderStyle = FormBorderStyle.FixedDialog,
            MaximizeBox = false, MinimizeBox = false, ClientSize = new Size(440,174),
            Font = new Font("Microsoft YaHei UI",10) }) {
            var allow = new Button { Text = "允许控制", DialogResult = DialogResult.Yes, Bounds = new Rectangle(206,120,100,36) };
            var deny = new Button { Text = "拒绝", DialogResult = DialogResult.No, Bounds = new Rectangle(318,120,100,36) };
            form.Controls.Add(new Label { Text = "已配对设备「" + client + "」请求加入当前桌面。", UseMnemonic=false, Bounds = new Rectangle(22,20,396,46) });
            form.Controls.Add(new Label { Text = "允许后，对方可查看桌面、操作键鼠，双向复制文本、图片和文件。", Bounds = new Rectangle(22,70,396,42) });
            form.Controls.Add(deny); form.Controls.Add(allow);
            form.CancelButton = deny; form.AcceptButton = deny;
            using (var timer = new Timer { Interval = 30000 }) {
                timer.Tick += delegate { form.Close(); };
                timer.Start();
                return form.ShowDialog() == DialogResult.Yes;
            }
        }
    }
    static void Host(SessionChannel channel = null) {
        string client = Console.ReadLine();
        if (!Environment.UserInteractive || !SystemInformation.TerminalServerSession) {
            Console.WriteLine("INACTIVE"); return;
        }
        if (client == null) return;
        if (channel != null) channel.WatchAgent();
        if (!Ask(client)) { Console.WriteLine("DENIED"); return; }
        var session = new RDPSession();
        var bar = new Form { Text = "QuickDesk · 正在共享桌面", TopMost = true,
            FormBorderStyle = FormBorderStyle.FixedToolWindow, StartPosition = FormStartPosition.Manual,
            Location = new Point(12,12), ClientSize = new Size(270,44) };
        var stop = new Button { Dock = DockStyle.Fill, Text = "结束与「" + client + "」的共享", UseMnemonic = false };
        stop.Click += delegate { bar.Close(); };
        bar.Controls.Add(stop);
        session.OnAttendeeConnected += delegate(object value) {
            ((IRDPSRAPIAttendee)value).ControlLevel = CTRL_LEVEL.CTRL_LEVEL_INTERACTIVE;
        };
        session.OnAttendeeDisconnected += delegate { bar.Close(); };
        // Do not carry a grant across a lock or an RDP disconnect.
        Microsoft.Win32.SystemEvents.SessionSwitch += delegate(object sender, Microsoft.Win32.SessionSwitchEventArgs e) {
            if (e.Reason == Microsoft.Win32.SessionSwitchReason.SessionLock ||
                e.Reason == Microsoft.Win32.SessionSwitchReason.RemoteDisconnect ||
                e.Reason == Microsoft.Win32.SessionSwitchReason.SessionLogoff) {
                if (bar.IsHandleCreated) bar.BeginInvoke(new Action(bar.Close));
            }
        };
        SharedInput.Host(session);
        session.Open();
        try {
            var password = Guid.NewGuid().ToString("N");
            var ticket = session.Invitations.CreateInvitation("QuickDesk","QuickDesk",password,1).ConnectionString;
            var address = (XmlElement)Parse(ticket).SelectSingleNode("/E/C/T/L[not(contains(@N, ':'))]");
            if (address == null) { Console.WriteLine("NOIP"); return; }
            int port = UInt16.Parse(address.GetAttribute("P"));
            string invitation = password + " " + Convert.ToBase64String(Utf8.GetBytes(ticket));
            if (channel == null) Console.WriteLine(address.GetAttribute("N") + ":" + port + " " + invitation);
            else channel.Open(System.Net.IPAddress.Parse(address.GetAttribute("N")), port, invitation);
            Application.Run(bar);
        } finally { session.Close(); }
    }
    sealed class Viewer : AxHost {
        public Viewer() : base("32BE5ED2-5C86-480F-A914-0FF8885A1B3F") {}
        public RDPViewer ControlApi { get { return (RDPViewer)GetOcx(); } }
    }
    static void View() {
        var args = Console.ReadLine().Split(' ');
        var doc = Parse(Utf8.GetString(Convert.FromBase64String(args[2])));
        // Only the authenticated peer supplies an invitation. Discard every
        // advertised route so the viewer can only use our loopback listener.
        if (doc.SelectNodes("/E/C/T").Count != 1 || doc.SelectNodes("//T").Count != 1)
            throw new FormatException();
        var transport = (XmlElement)doc.SelectSingleNode("/E/C/T");
        var endpoint = doc.CreateElement("L");
        endpoint.SetAttribute("P", UInt16.Parse(args[0]).ToString());
        endpoint.SetAttribute("N","127.0.0.1");
        while (transport.HasChildNodes) transport.RemoveChild(transport.FirstChild);
        transport.AppendChild(endpoint);
        var form = new Form { Text = "QuickDesk · 加入现有会话", StartPosition = FormStartPosition.CenterScreen,
            ClientSize = new Size(1080,760), MinimumSize = new Size(480,320) };
        var view = new Viewer { Dock = DockStyle.Fill };
        form.Controls.Add(view);
        form.Show();
        var api = view.ControlApi;
        api.OnConnectionFailed += delegate { Console.WriteLine("FAILED"); form.Close(); };
        api.OnConnectionTerminated += delegate { form.Close(); };
        api.OnConnectionEstablished += delegate {
            form.BeginInvoke(new Action(delegate {
                form.TopMost = true;
                form.Activate();
                view.Focus();
                form.TopMost = false;
                Console.WriteLine("READY");
            }));
        };
        SharedInput.View(api, form);
        api.SmartSizing = true;
        api.Connect(doc.OuterXml,"QuickDesk",args[1]);
        Application.Run(form);
    }
}
