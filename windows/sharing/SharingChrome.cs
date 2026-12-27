using System.Reflection;
using System.Windows;
using System.Windows.Markup;
using System.Windows.Media;
using Microsoft.Win32;

static class SharingChrome {
    static T Load<T>(string resource) {
        using (var xaml = Assembly.GetExecutingAssembly().GetManifestResourceStream(resource)) {
            return (T)XamlReader.Load(xaml);
        }
    }

    public static Window CreateWindow(string resource, string theme) {
        var window = Load<Window>(resource);
        window.Resources.MergedDictionaries.Add(Load<ResourceDictionary>("SharingControls.xaml"));
        ApplyPalette(window.Resources, theme);
        return window;
    }

    public static bool IsDark(string theme) {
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
            palette["Danger"] = SystemColors.WindowBrush;
            palette["DangerText"] = SystemColors.WindowTextBrush;
            palette["DangerHover"] = SystemColors.ControlBrush;
            palette["Status"] = SystemColors.HighlightBrush;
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
        palette["Danger"] = new SolidColorBrush(ColorFrom(dark ? "#26f43f5e" : "#fef2f2"));
        palette["DangerText"] = new SolidColorBrush(ColorFrom(dark ? "#f87171" : "#dc2626"));
        palette["DangerHover"] = new SolidColorBrush(ColorFrom(dark ? "#38f43f5e" : "#ffe4e6"));
        palette["Status"] = new SolidColorBrush(ColorFrom(dark ? "#4ade80" : "#138a4b"));
    }
}
