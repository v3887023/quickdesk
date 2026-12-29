use super::*;

fn sample_dev(preset: &str, w: u32, h: u32, fs: bool) -> DeviceConfig {
    DeviceConfig {
        id: "d1".to_string(),
        name: "Test".to_string(),
        os: "windows".to_string(),
        mode: "rdp".to_string(),
        peer_id: "123456789".to_string(),
        auth_mode: "trusted_key".to_string(),
        peer_pk_b64: String::new(),
        password: String::new(),
        remote_host: "127.0.0.1".to_string(),
        remote_port: 3389,
        local_port: 13389,
        force_relay: false,
        rdp_client: Client::default(),
        rdp_username: String::new(),
        rdp_domain: String::new(),
        rdp_preset: preset.to_string(),
        rdp_width: w,
        rdp_height: h,
        rdp_fullscreen: fs,
        custom_cmd: String::new(),
        pinned: false,
        group: String::new(),
        last_connected_ts: 0,
    }
}

#[test]
fn test_mstsc_args_presets_and_custom() {
    assert_eq!(
        mstsc_args("127.0.0.1", 13389, &sample_dev("4k_fullscreen", 0, 0, true)),
        vec!["/v:127.0.0.1:13389", "/w:3840", "/h:2160", "/f"]
    );
    assert_eq!(
        mstsc_args("127.0.0.1", 13389, &sample_dev("2k_window", 0, 0, false)),
        vec!["/v:127.0.0.1:13389", "/w:2560", "/h:1440"]
    );
    assert_eq!(
        mstsc_args("127.0.0.1", 13389, &sample_dev("custom", 3440, 1440, false)),
        vec!["/v:127.0.0.1:13389", "/w:3440", "/h:1440"]
    );
    assert_eq!(
        mstsc_args("127.0.0.1", 13389, &sample_dev("custom", 3840, 1600, true)),
        vec!["/v:127.0.0.1:13389", "/w:3840", "/h:1600", "/f"]
    );
    assert_eq!(
        mstsc_args(
            "127.0.0.1",
            13389,
            &sample_dev("fullscreen_auto", 0, 0, true)
        ),
        vec!["/v:127.0.0.1:13389", "/f"]
    );
    assert_eq!(
        mstsc_args("127.0.0.1", 13389, &sample_dev("multimon", 0, 0, true)),
        vec!["/v:127.0.0.1:13389", "/multimon"]
    );
}

#[test]
fn dual_presets_use_one_command_and_two_equal_screens() {
    for (preset, screen) in [
        ("dual_1080p_window", "1920x1080"),
        ("dual_2k_window", "2560x1440"),
    ] {
        let dev = sample_dev(preset, 0, 0, true);
        let args = quickrdp_args("127.0.0.1", 3389, &dev, &once(), &AppConfig::default()).unwrap();
        assert_eq!(
            args.iter().filter(|s| s.starts_with("--screen=")).count(),
            2
        );
        assert_eq!(
            args.iter()
                .filter(|s| **s == format!("--screen={screen}@auto"))
                .count(),
            2
        );
        assert!(!args.contains(&"--fullscreen".into()));
        assert_eq!(
            mstsc_args("127.0.0.1", 3389, &dev),
            ["/v:127.0.0.1:3389", "/multimon"]
        );
    }
}

#[test]
fn lan_devices_are_private_and_never_retain_pairing_secrets() {
    let mut d = sample_dev("1080p_window", 0, 0, false);
    d.auth_mode = "lan".into();
    for bad in [
        "8.8.8.8",
        "127.0.0.1",
        "[::1]",
        "10.0.0.1:3389",
        "example.com",
    ] {
        d.peer_id = bad.into();
        assert!(normalize(&mut d).is_err());
    }
    d.peer_id = " 172.16.1.20 ".into();
    d.password = "pairing_secret".into();
    d.force_relay = true;
    d.remote_port = 65536;
    assert!(normalize(&mut d).is_err());
    d.remote_port = 3389;
    normalize(&mut d).unwrap();
    assert_eq!(d.peer_id, "172.16.1.20");
    assert_eq!(d.local_port, 0);
    assert!(!d.force_relay);
    assert!(d.password.is_empty() && d.remote_host.is_empty());
}

fn once() -> Login {
    serde_json::from_str(r#"{"client":"quickrdp","username":"Administrator","domain":"LAB","password":"example-only"}"#).unwrap()
}

#[test]
fn quickrdp_requests_remote_animations_by_default_and_respects_opt_out() {
    let device = sample_dev("1080p_window", 0, 0, false);
    for config in [
        serde_json::from_str::<AppConfig>("{}").unwrap(),
        AppConfig::default(),
        serde_json::from_str::<AppConfig>(r#"{"rdp_keep_animations":false}"#).unwrap(),
    ] {
        let args = quickrdp_args("127.0.0.1", 3389, &device, &once(), &config).unwrap();
        assert_eq!(args.iter().any(|arg| arg == "--keep-animations"), config.rdp_keep_animations);
    }
    assert!(serde_json::from_str::<AppConfig>("{}").unwrap().rdp_keep_animations);
    assert!(AppConfig::default().rdp_keep_animations);
    assert!(!serde_json::from_str::<AppConfig>(r#"{"rdp_keep_animations":false}"#).unwrap().rdp_keep_animations);
}

#[test]
fn workspace_clipboard_is_opt_in_for_each_login() {
    let mut cfg = AppConfig::default();
    let dev = sample_dev("dual_2k_window", 0, 0, false);
    let mut login = once();
    for global in [true, false] {
        cfg.rdp_redirect_clipboard = global;
        for enabled in [true, false] {
            login.clipboard = enabled;
            let args = quickrdp_args("127.0.0.1", 3389, &dev, &login, &cfg).unwrap();
            let expected = if crate::edition::DEV { enabled } else { global };
            assert_eq!(args.iter().any(|arg| arg == "--no-clipboard"), !expected);
        }
    }
    assert!(!once().clipboard);
    assert!(!serde_json::to_string(&dev).unwrap().contains("clipboard"));
}

#[test]
fn override_does_not_persist_or_leak_secrets() {
    let mut d = sample_dev("1080p_window", 0, 0, false);
    d.password = "pair-secret".into();
    let login = Login::resolve(&d, Some(once())).unwrap();
    assert_eq!(d.rdp_client, Client::Mstsc);
    assert_eq!(login.client, Client::QuickRdp);
    assert_eq!(d.password, "pair-secret");
    let args = quickrdp_args("127.0.1.2", 39300, &d, &login, &AppConfig::default()).unwrap();
    assert!(args.contains(&"--screen=1920x1080@auto".to_string()));
    assert!(args.contains(&"--domain=LAB".to_string()));
    assert!(!args.iter().any(|s| s.contains("secret")
        || s.contains("example-only")
        || s.contains("password")
        || s == "--fullscreen"));
    assert!(!serde_json::to_string(&d).unwrap().contains("example-only"));
    assert_eq!(Login::resolve(&d, None).unwrap().client, Client::Mstsc);
    d.rdp_client = Client::QuickRdp;
    d.rdp_username = "User".into();
    assert!(Login::resolve(&d, None).is_err());
    d.rdp_preset = "multimon".into();
    assert!(Login::resolve(&d, Some(once())).is_err());
    let native = Login::resolve(
        &d,
        Some(serde_json::from_str(r#"{"client":"mstsc"}"#).unwrap()),
    )
    .unwrap();
    assert_eq!(native.client, Client::Mstsc);
    assert_eq!(d.rdp_client, Client::QuickRdp);
}

#[test]
fn duplicate_click_and_stale_exit_cannot_replace_new_session() {
    let map = crate::launcher::TunnelMap::default();
    let old = Session::reserve(&map, "test").unwrap();
    assert!(Session::reserve(&map, "test").is_err());
    crate::launcher::stop_device_tunnel("test", &map);
    let new = Session::reserve(&map, "test").unwrap();
    drop(old);
    assert!(map.lock().unwrap().contains_key("test"));
    drop(new);
    assert!(map.lock().unwrap().is_empty());
}

#[tokio::test]
async fn missing_server_cleans_up_without_starting_a_client() {
    let map = crate::launcher::TunnelMap::default();
    let d = sample_dev("1080p_window", 0, 0, false);
    let session = Session::reserve(&map, &d.id).unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let notify: crate::launcher::Notify =
        std::sync::Arc::new(move |_, message, phase, _| tx.send((message, phase)).unwrap());
    session
        .run(AppConfig::default(), d, Some(once()), notify, None)
        .await;
    let (message, phase) = rx.recv().await.unwrap();
    assert_eq!(phase, crate::launcher::ConnPhase::Idle);
    assert!(message.starts_with("连接失败") && !message.contains("example-only"));
    assert!(map.lock().unwrap().is_empty());
}

#[test]
fn quickview_requires_a_supported_build_and_private_mac_lan() {
    let mut d = sample_dev("1080p_window", 0, 0, false);
    d.mode = "quickview".into();
    d.os = "macos".into();
    d.peer_id = "192.168.1.20".into();
    d.remote_port = 22;
    assert_eq!(normalize(&mut d).is_ok(), crate::edition::QUICKVIEW);
    d.auth_mode = "lan".into();
    d.rdp_username = "unused".into();
    assert_eq!(normalize(&mut d).is_ok(), crate::edition::QUICKVIEW);
    if crate::edition::QUICKVIEW {
        assert!(d.rdp_username.is_empty());
    }
    d.peer_id = "203.0.113.5".into();
    assert!(normalize(&mut d).is_err());
    d.peer_id = "192.168.1.20".into();
    d.remote_port = 2222;
    assert!(normalize(&mut d).is_err());
    d.remote_port = 22;
    d.os = "windows".into();
    assert!(normalize(&mut d).is_err());
}

#[cfg(windows)]
#[test]
fn saved_credentials_follow_the_same_rdp_target_after_normalization() {
    let mut device = sample_dev("1080p_window", 1920, 1080, false);
    device.auth_mode = "lan".into();
    device.peer_id = "192.168.8.20".into();
    let before = credentials::endpoint(&device);
    normalize(&mut device).unwrap();
    assert_eq!(credentials::endpoint(&device), before);
    device.name = "Renamed device".into();
    assert_eq!(credentials::endpoint(&device), before);
    device.remote_port += 1;
    assert_ne!(credentials::endpoint(&device), before);

    let mut paired = sample_dev("1080p_window", 1920, 1080, false);
    let before = credentials::endpoint(&paired);
    paired.peer_pk_b64 = "different-peer-key".into();
    assert_ne!(credentials::endpoint(&paired), before);
}

#[cfg(windows)]
#[test]
fn paired_rdp_credentials_survive_quickview_round_trip() {
    let mut rdp_dev = sample_dev("2k_fullscreen", 0, 0, true);
    rdp_dev.auth_mode = "trusted_key".into();
    rdp_dev.peer_pk_b64 = "test-peer-pk".into();
    rdp_dev.rdp_username = "Alice".into();
    rdp_dev.rdp_domain = "CORP".into();
    normalize(&mut rdp_dev).unwrap();
    let initial_endpoint = credentials::endpoint(&rdp_dev);

    let mut qv_dev = rdp_dev.clone();
    qv_dev.mode = "quickview".into();
    assert_eq!(normalize(&mut qv_dev).is_ok(), crate::edition::QUICKVIEW);
    assert_eq!(qv_dev.rdp_username, "Alice");
    assert_eq!(qv_dev.rdp_domain, "CORP");
    assert!(!crate::commands::should_forget_rdp_credentials(&rdp_dev, &qv_dev));

    let mut restored = qv_dev.clone();
    restored.mode = "rdp".into();
    normalize(&mut restored).unwrap();
    assert_eq!(restored.rdp_username, "Alice");
    assert_eq!(restored.rdp_domain, "CORP");
    assert_eq!(credentials::endpoint(&restored), initial_endpoint);
    assert!(!crate::commands::should_forget_rdp_credentials(&qv_dev, &restored));

    let mut changed_peer = rdp_dev.clone();
    changed_peer.peer_id = "987654321".into();
    assert!(crate::commands::should_forget_rdp_credentials(&rdp_dev, &changed_peer));

    let mut changed_port = rdp_dev.clone();
    changed_port.remote_port = 3390;
    assert!(crate::commands::should_forget_rdp_credentials(&rdp_dev, &changed_port));
}
