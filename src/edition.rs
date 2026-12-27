//! Build-time boundaries for side-by-side Windows development.
pub const DEV: bool = cfg!(feature = "dev-instance");
pub const QUICKVIEW: bool = cfg!(all(
    windows,
    any(feature = "dev-instance", feature = "desktop-release")
));
pub const NAME: &str = if DEV { "QuickDesk Dev" } else { "QuickDesk" };
pub const CONFIG_FILE: &str = if DEV {
    "quickdesk-dev.local.json"
} else {
    "quickdesk.json"
};

pub fn configure(context: &mut tauri::Context<tauri::Wry>) {
    if DEV {
        context.config_mut().identifier = "com.quickdesk.dev".into();
        context.config_mut().product_name = Some(NAME.into());
        context.package_info_mut().name = NAME.into();
        context.set_default_window_icon(Some(tauri::image::Image::new_owned(
            crate::icon::tray_icon_rgba_32(),
            32,
            32,
        )));
    }
}

pub fn local_port(requested: u16) -> u16 {
    if DEV {
        0
    } else {
        requested
    }
}

pub fn webview<'a>(
    app: &'a tauri::AppHandle,
    label: &str,
    page: &str,
) -> tauri::WebviewWindowBuilder<'a, tauri::Wry, tauri::AppHandle> {
    let builder = tauri::WebviewWindowBuilder::new(app, label, tauri::WebviewUrl::App(page.into()));
    #[cfg(windows)]
    if DEV {
        // Both windows share the development profile, never the installed WebView.
        return builder
            .data_directory(crate::config::config_file_path().with_file_name("WebView2"));
    }
    builder
}

pub fn require_standard() -> Result<(), String> {
    if DEV {
        Err("QuickDesk Dev 不允许此操作，请使用独立测试机验证".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_policy() {
        let mut context = tauri::generate_context!();
        configure(&mut context);
        let path = crate::config::config_file_path();
        if cfg!(feature = "dev-instance") {
            assert_eq!(context.config().identifier, "com.quickdesk.dev");
            assert!(path.ends_with("quickdesk-dev.local.json"));
            assert_eq!(local_port(13389), 0);
            assert!(require_standard().is_err());
        } else {
            assert_eq!(context.config().identifier, "com.quickdesk.app");
            assert!(path.ends_with("quickdesk.json"));
            assert_eq!(local_port(13389), 13389);
            assert!(require_standard().is_ok());
        }
    }
}
