fn main() {
    println!("cargo:rerun-if-env-changed=QUICKDESK_RELEASE_PAYLOAD");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var_os("CARGO_FEATURE_DESKTOP_RELEASE").is_some()
    {
        let payload = std::path::PathBuf::from(
            std::env::var_os("QUICKDESK_RELEASE_PAYLOAD")
                .expect("Build the Windows release with scripts/package-windows.ps1"),
        );
        let payload = payload.canonicalize().expect("Windows release payload");
        for (name, relative) in [
            ("QUICKDESK_PACKAGED_RDP", "quickrdp.exe"),
            ("QUICKDESK_PACKAGED_SHARE", "QuickDeskShare.exe"),
            ("QUICKDESK_PACKAGED_QUICKVIEW", "QuickViewCursor.exe"),
            ("QUICKDESK_PACKAGED_QUICKVIEW_HOST", "QuickViewHost.exe"),
        ] {
            let file = payload.join(relative);
            assert!(
                file.is_file(),
                "Missing Windows release component: {relative}"
            );
            println!("cargo:rerun-if-changed={}", file.display());
            println!("cargo:rustc-env={name}={}", file.display());
        }
    }
    tauri_build::build()
}
