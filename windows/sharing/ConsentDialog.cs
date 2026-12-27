using System;
using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Markup;
using System.Windows.Media;
using System.Windows.Threading;
using Microsoft.Win32;

// The sharing helper owns this window in the RDP user's session. The desktop
// app and its WebView are not needed to show it or collect the decision.
static class ConsentDialog {
    public static bool Ask(string client, string theme) {
        Window window;
        using (var xaml = Assembly.GetExecutingAssembly().GetManifestResourceStream("ConsentDialog.xaml")) {
            window = (Window)XamlReader.Load(xaml);
        }
        ApplyPalette(window.Resources, theme);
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

    static bool IsDark(string theme) {
        if (theme == "dark") return true;
        if (theme == "light") return false;
        using (var key = Registry.CurrentUser.OpenSubKey(@"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")) {
            return key != null && Equals(key.GetValue("AppsUseLightTheme"), 0);
        }
    }

    static Color ColorFrom(string value) {
        return (Color)ColorConverter.ConvertFromString(value);
    }

    static void ApplyPalette(ResourceDictionary palette, string theme) {
        if (SystemParameters.HighContrast) {
            palette["Surface"] = SystemColors.WindowBrush;
            palette["Border"] = SystemColors.WindowTextBrush;
            palette["Text"] = SystemColors.WindowTextBrush;
            palette["Secondary"] = SystemColors.WindowTextBrush;
            palette["Hover"] = SystemColors.ControlBrush;
            palette["Focus"] = SystemColors.HighlightBrush;
            palette["Primary"] = SystemColors.HighlightBrush;
            palette["PrimaryText"] = SystemColors.HighlightTextBrush;
            palette["PrimaryHover"] = SystemColors.HighlightBrush;
            return;
        }

        // Match the light and dark modal and button tokens in ui/src/styles/base.css.
        bool dark = IsDark(theme);
        palette["Surface"] = new SolidColorBrush(ColorFrom(dark ? "#1e1e20" : "#ffffff"));
        palette["Border"] = new SolidColorBrush(ColorFrom(dark ? "#2b2b2f" : "#ececef"));
        palette["Text"] = new SolidColorBrush(ColorFrom(dark ? "#f2f2f3" : "#111318"));
        palette["Secondary"] = new SolidColorBrush(ColorFrom(dark ? "#a1a1a8" : "#525866"));
        palette["Hover"] = new SolidColorBrush(ColorFrom(dark ? "#242427" : "#f5f6f8"));
        palette["Focus"] = new SolidColorBrush(ColorFrom(dark ? "#a1a1a8" : "#525866"));
        palette["Primary"] = new LinearGradientBrush(
            ColorFrom(dark ? "#ffffff" : "#272930"),
            ColorFrom(dark ? "#e4e4e7" : "#141519"), 90);
        palette["PrimaryText"] = new SolidColorBrush(ColorFrom(dark ? "#141415" : "#ffffff"));
        palette["PrimaryHover"] = new SolidColorBrush(ColorFrom(dark ? "#ffffff" : "#272930"));
    }
}
