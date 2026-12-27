//! Recreate Windows WebViews after their shared browser process exits.
use std::time::Duration;
use tauri::WebviewWindow;
use webview2_com::{Microsoft::Web::WebView2::Win32::*, ProcessFailedEventHandler};
use windows_core::Interface;

pub(crate) const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
];

pub(crate) fn watch(window: &WebviewWindow, recover: impl FnOnce() + Send + 'static) {
    let span = crate::diagnostics::Span::new("webview");
    let install = span.clone();
    if window
        .with_webview(move |platform| {
            // The callback and the controller are both accessed on the WebView UI thread.
            let result = unsafe {
                platform.controller().CoreWebView2().and_then(|webview| {
                    let mut recover = Some(recover);
                    webview.add_ProcessFailed(
                        &ProcessFailedEventHandler::create(Box::new(move |sender, args| {
                            let Some(args) = args else { return Ok(()) };
                            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                            args.ProcessFailedKind(&mut kind)?;
                            let reason = args
                                .cast::<ICoreWebView2ProcessFailedEventArgs2>()
                                .ok()
                                .and_then(|args| {
                                    let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                                    args.Reason(&mut reason).ok().map(|_| i64::from(reason.0))
                                })
                                .unwrap_or(-1);
                            span.event("process_failed", &[("type", i64::from(kind.0)), ("reason", reason)]);
                            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                                if let Some(recover) = recover.take() {
                                    recover();
                                }
                            } else if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED {
                                if let Some(sender) = sender {
                                    let _ = sender.Reload();
                                }
                            }
                            Ok(())
                        })),
                        &mut 0,
                    )
                })
            };
            if result.is_err() {
                install.mark("watch_failed");
            }
        })
        .is_err()
    {
        crate::diagnostics::Span::new("webview").mark("watch_failed");
    }
}
