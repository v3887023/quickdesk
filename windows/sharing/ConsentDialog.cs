using System;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;

// The sharing helper owns this window in the RDP user's session. The desktop
// app and its WebView are not needed to show it or collect the decision.
static class ConsentDialog {
    public static bool Ask(string client, string theme) {
        var window = SharingChrome.CreateWindow("ConsentDialog.xaml", theme);
        ((TextBlock)window.FindName("Request")).Text = "已配对设备「" + client + "」请求加入当前桌面。";
        var deny = (Button)window.FindName("Deny");
        var allow = (Button)window.FindName("Allow");
        var close = (Button)window.FindName("CloseButton");
        deny.Click += delegate { window.DialogResult = false; };
        close.Click += delegate { window.DialogResult = false; };
        allow.Click += delegate { window.DialogResult = true; };
        window.ContentRendered += delegate { deny.Focus(); };

        var timer = new DispatcherTimer { Interval = TimeSpan.FromSeconds(30) };
        timer.Tick += delegate { window.Close(); };
        timer.Start();
        try { return window.ShowDialog() == true; }
        finally { timer.Stop(); }
    }
}
