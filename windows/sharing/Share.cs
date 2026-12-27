using System;
using System.Runtime.InteropServices;
using System.Text;
using System.Windows.Forms;
using System.Windows.Threading;
using System.Xml;
using RDPCOMAPILib;

// The parent owns the authenticated connection. Nothing is written to disk.
static class Share {
    static readonly UTF8Encoding Utf8 = new UTF8Encoding(false);
    [STAThread] static void Main(string[] args) {
        if (args.Length == 1 && args[0] == "view") ViewerFrame.EnableDpiScaling();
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
    static void Host(SessionChannel channel = null) {
        string client = Console.ReadLine();
        string theme = Console.ReadLine();
        if (!Environment.UserInteractive || !SystemInformation.TerminalServerSession) {
            Console.WriteLine("INACTIVE"); return;
        }
        if (client == null) return;
        if (channel != null) channel.WatchAgent();
        if (!ConsentDialog.Ask(client, theme)) { Console.WriteLine("DENIED"); return; }
        var session = new RDPSession();
        var bar = SharingChrome.CreateWindow("SharingBar.xaml", theme);
        var workArea = System.Windows.SystemParameters.WorkArea;
        bar.Left = workArea.Left;
        bar.Top = workArea.Top;
        ((System.Windows.Controls.TextBlock)bar.FindName("Peer")).Text = client;
        var stop = (System.Windows.Controls.Button)bar.FindName("Stop");
        stop.Click += delegate { bar.Close(); };
        bar.Closed += delegate { bar.Dispatcher.BeginInvokeShutdown(DispatcherPriority.Background); };
        Action close = delegate {
            bar.Dispatcher.BeginInvoke(new Action(delegate {
                if (bar.IsLoaded) bar.Close();
            }));
        };
        session.OnAttendeeConnected += delegate(object value) {
            ((IRDPSRAPIAttendee)value).ControlLevel = CTRL_LEVEL.CTRL_LEVEL_INTERACTIVE;
        };
        session.OnAttendeeDisconnected += delegate { close(); };
        // Do not carry a grant across a lock or an RDP disconnect.
        Microsoft.Win32.SessionSwitchEventHandler sessionSwitch = delegate(object sender, Microsoft.Win32.SessionSwitchEventArgs e) {
            if (e.Reason == Microsoft.Win32.SessionSwitchReason.SessionLock ||
                e.Reason == Microsoft.Win32.SessionSwitchReason.RemoteDisconnect ||
                e.Reason == Microsoft.Win32.SessionSwitchReason.SessionLogoff) {
                close();
            }
        };
        SharedInput.Host(session);
        session.Open();
        Microsoft.Win32.SystemEvents.SessionSwitch += sessionSwitch;
        try {
            var password = Guid.NewGuid().ToString("N");
            var ticket = session.Invitations.CreateInvitation("QuickDesk","QuickDesk",password,1).ConnectionString;
            var address = (XmlElement)Parse(ticket).SelectSingleNode("/E/C/T/L[not(contains(@N, ':'))]");
            if (address == null) { Console.WriteLine("NOIP"); return; }
            int port = UInt16.Parse(address.GetAttribute("P"));
            string invitation = password + " " + Convert.ToBase64String(Utf8.GetBytes(ticket));
            bar.Show();
            if (channel == null) Console.WriteLine(address.GetAttribute("N") + ":" + port + " " + invitation);
            else channel.Open(System.Net.IPAddress.Parse(address.GetAttribute("N")), port, invitation);
            Dispatcher.Run();
        } finally {
            Microsoft.Win32.SystemEvents.SessionSwitch -= sessionSwitch;
            session.Close();
        }
    }
    sealed class Viewer : AxHost {
        public Viewer() : base("32BE5ED2-5C86-480F-A914-0FF8885A1B3F") {}
        public RDPViewer ControlApi { get { return (RDPViewer)GetOcx(); } }
    }
    static void View() {
        var args = Console.ReadLine().Split(' ');
        string theme = Console.ReadLine();
        string device = Console.ReadLine();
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
        var form = new ViewerFrame(device, theme);
        var view = new Viewer { Dock = DockStyle.Fill };
        form.Controls.Add(view);
        form.Show();
        var api = view.ControlApi;
        bool closing = false, remoteEnded = false;
        form.FormClosing += delegate {
            closing = true;
            if (!remoteEnded) Console.WriteLine("USER_CLOSED");
            try { api.Disconnect(); }
            catch (COMException) {} // The remote side can already be gone.
        };
        api.OnConnectionFailed += delegate {
            if (closing) return;
            remoteEnded = true;
            Console.WriteLine("FAILED");
            form.Close();
        };
        api.OnConnectionTerminated += delegate {
            if (closing) return;
            remoteEnded = true;
            form.Close();
        };
        api.OnConnectionEstablished += delegate {
            if (closing) return;
            form.BeginInvoke(new Action(delegate {
                if (closing) return;
                form.TopMost = true;
                form.Activate();
                view.Focus();
                form.TopMost = false;
                form.SetConnected();
                Console.WriteLine("READY");
            }));
        };
        SharedInput.View(api, form);
        api.SmartSizing = true;
        api.Connect(doc.OuterXml,"QuickDesk",args[1]);
        Application.Run(form);
    }
}
