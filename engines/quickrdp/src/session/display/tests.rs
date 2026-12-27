use super::*;
use crate::screens::parse_screen_spec;
use ironrdp::pdu::gcc::MonitorFlags;

fn layout(labels: &[&str]) -> ScreenLayout {
    let specs: Vec<_> = labels
        .iter()
        .map(|s| parse_screen_spec(s).unwrap())
        .collect();
    ScreenLayout::from_specs(&specs).unwrap()
}

fn pending(labels: &[&str]) -> DisplayControl {
    DisplayControl {
        pending: Some(Pending {
            layout: layout(labels),
            sent_at: Instant::now(),
            complete: false,
        }),
    }
}

#[test]
fn mixed_scales_pair_desktop_and_device_factors() {
    let layout = layout(&[
        "1920x1080@125",
        "2560x1440@150",
        "1080x1920@200",
        "1280x720@100",
    ]);
    let caps = DisplayControlCapabilities::new(4, 3840, 2400).unwrap();
    let request = encode_layout(&layout, &caps).unwrap();
    assert_eq!(request.desktop_size(), (6840, 1920));
    let monitors = request.monitors();
    assert_eq!(monitors.len(), 4);
    assert!(monitors[0].is_primary());
    assert_eq!(monitors[0].position(), Some((0, 0)));
    assert_eq!(monitors[1].position(), Some((1920, 0)));
    assert_eq!(monitors[2].position(), Some((4480, 0)));
    assert_eq!(monitors[3].position(), Some((5560, 0)));
    assert_eq!(
        monitors[2].orientation(),
        Some(MonitorOrientation::Portrait)
    );
    for (entry, (desktop, device)) in
        monitors
            .iter()
            .zip([(125, 100), (150, 140), (200, 180), (100, 100)])
    {
        assert_eq!(entry.desktop_scale_factor(), Some(desktop));
        assert_eq!(entry.device_scale_factor().unwrap().value(), device);
        assert!(entry.physical_dimensions().is_some());
    }
}

#[test]
fn never_silently_drop_a_screen_or_truncate_pixels() {
    let caps = DisplayControlCapabilities::single_monitor();
    assert!(encode_layout(&layout(&["1920x1080", "1280x720"]), &caps).is_err());
    assert!(encode_layout(&layout(&["7680x4320"]), &caps).is_err());
    assert!(encode_layout(&layout(&["1279x720"]), &caps).is_err());
}

#[test]
fn scale_only_still_requires_an_explicit_server_event() {
    let mut state = pending(&["1920x1080@150"]);
    assert!(state.take().is_none());
    state.reset((1280, 720));
    assert!(state.take().is_none());
    state.reset((1920, 1080));
    assert_eq!(state.take().unwrap().unwrap()[0].scale, 150);
    assert!(state.take().is_none());
}

#[test]
fn validate_monitor_origins_and_wait_for_matching_image() {
    let mut state = pending(&["1920x1080@125", "1280x720@100"]);
    let mut monitors = [
        Monitor {
            left: 0,
            top: 0,
            right: 1919,
            bottom: 1079,
            flags: MonitorFlags::PRIMARY,
        },
        Monitor {
            left: 1920,
            top: 0,
            right: 3199,
            bottom: 719,
            flags: MonitorFlags::empty(),
        },
    ];
    state.monitors(&monitors, (1920, 1080));
    assert!(state.take().is_none());
    monitors[1].left += 1;
    state.monitors(&monitors, (3200, 1080));
    assert!(state.take().is_none());
    monitors[1].left -= 1;
    state.monitors(&monitors, (3200, 1080));
    assert_eq!(state.take().unwrap().unwrap().len(), 2);
}

#[test]
fn timeout_frees_pending_request_and_ignores_late_reset() {
    let mut state = pending(&["1280x720"]);
    state.pending.as_mut().unwrap().sent_at -= TIMEOUT;
    assert!(state.take().unwrap().is_err());
    state.reset((1280, 720));
    assert!(state.take().is_none());
}
