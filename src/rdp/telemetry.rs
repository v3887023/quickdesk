//! stderr 与登录/控制管道隔离。只接受固定名称和有界整数，其它内容一律丢弃。
use crate::diagnostics::Span;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};

type Sample = (&'static str, Vec<(&'static str, i64)>);

fn parse(line: &str, pid: u32) -> Option<Sample> {
    let mut words = line.strip_prefix("QDLAYOUT v1 ")?.split(' ');
    let (event, keys): (&'static str, &[&'static str]) = match words.next()? {
        "negotiated" => ("negotiated", &[]),
        "first_update" => ("first_update", &[]),
        "first_present" => ("first_present", &["screen"]),
        "stream" => (
            "stream",
            &[
                "elapsed_ms",
                "pdus",
                "pdu_age_ms",
                "max_pdu_gap_ms",
                "updates",
                "update_age_ms",
                "max_update_gap_ms",
            ],
        ),
        "present" => (
            "present",
            &[
                "screen",
                "visible",
                "elapsed_ms",
                "frames",
                "frame_age_ms",
                "max_frame_gap_ms",
                "errors",
            ],
        ),
        "render_failure" => ("render_failure", &[]),
        "terminate" => ("terminate", &["origin", "rdp_error"]),
        "decode" => ("decode_error", &["kind", "os_error"]),
        "panic" => ("child_panic", &[]),
        "read" => ("read_error", &["kind", "os_error"]),
        "write" => ("write_error", &["kind", "os_error"]),
        "dial" => ("dial_error", &["kind", "os_error"]),
        "x224" => ("x224_error", &["kind", "os_error"]),
        "tls" => ("tls_error", &["kind", "os_error"]),
        "handshake" => ("handshake_error", &["kind", "os_error"]),
        _ => return None,
    };
    let mut fields = vec![("child_pid", i64::from(pid))];
    for &key in keys {
        let value = words.next()?.parse::<i64>().ok()?;
        let valid = match key {
            "screen" => (1..=4).contains(&value),
            "visible" => (0..=1).contains(&value),
            "origin" => (1..=3).contains(&value),
            "rdp_error" => (-1..=i64::from(u32::MAX)).contains(&value),
            "os_error" => i32::try_from(value).is_ok(),
            "kind" => {
                // 与 quickrdp::health::fault 的数值对应，不接受子进程传入的文本。
                let label = *[
                    "non_io",
                    "reset",
                    "aborted",
                    "refused",
                    "unexpected_eof",
                    "broken_pipe",
                    "timed_out",
                    "not_connected",
                    "network_down",
                    "network_unreachable",
                    "host_unreachable",
                    "invalid_data",
                    "write_zero",
                    "permission_denied",
                    "other_io",
                ]
                .get(usize::try_from(value).ok()?)?;
                fields.push((label, 1));
                true
            }
            _ if key.ends_with("_age_ms") => value >= -1,
            _ => value >= 0,
        };
        if !valid {
            return None;
        }
        fields.push((key, value));
    }
    words.next().is_none().then_some((event, fields))
}

const MAX_LINE: usize = 256;
pub(super) async fn drain(stream: impl AsyncRead + Unpin, span: Span, pid: u32) {
    #[cfg(feature = "dev-instance")]
    let manual = std::env::var_os("QUICKDESK_DISPLAY_DIAGNOSTICS").is_some();
    let mut reader = BufReader::new(stream);
    let mut line = Vec::with_capacity(MAX_LINE + 1);
    loop {
        let bytes = match reader.fill_buf().await {
            Ok([]) => break,
            Ok(buf) => buf,
            Err(e) => {
                span.io("stderr_error", &e);
                break;
            }
        };
        let end = bytes.iter().position(|b| *b == b'\n');
        let len = end.unwrap_or(bytes.len());
        line.extend_from_slice(&bytes[..len.min(MAX_LINE + 1 - line.len())]);
        reader.consume(len + usize::from(end.is_some()));
        if end.is_none() {
            continue;
        }
        if let Some(text) = std::str::from_utf8(&line)
            .ok()
            .filter(|_| line.len() <= MAX_LINE)
        {
            let text = text.strip_suffix('\r').unwrap_or(text);
            let sample = parse(text, pid);
            #[cfg(feature = "dev-instance")]
            if manual && (sample.is_some() || legacy(text)) {
                use std::io::Write;
                if let Ok(exe) = std::env::current_exe() {
                    if let Ok(mut out) = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(exe.with_file_name("display.log"))
                    {
                        let _ = writeln!(out, "{text}");
                    }
                }
            }
            if let Some((event, fields)) = sample {
                span.event(event, &fields);
            }
        }
        line.clear();
    }
}

// 手动开发诊断仍使用原 display.log 格式。# 仅匹配十进制数，? 仅匹配布尔值。
#[cfg(any(test, feature = "dev-instance"))]
fn legacy(line: &str) -> bool {
    let Some(text) = line.strip_prefix("QDLAYOUT ") else {
        return false;
    };
    [
        "reactivating",
        "timeout",
        "present screen=# frames=# elapsed_ms=#",
        "child closed index=#",
        "session ended error=?",
        "send count=# size=(#, #) caps=#/#",
        "reset size=(#, #)",
        "monitors count=# matches=? current=(#, #)",
    ]
    .iter()
    .any(|pattern| {
        let mut tail = text;
        for ch in pattern.chars() {
            let next = match ch {
                '#' => Some(tail.trim_start_matches(|c: char| c.is_ascii_digit()))
                    .filter(|s| s.len() < tail.len()),
                '?' => tail
                    .strip_prefix("true")
                    .or_else(|| tail.strip_prefix("false")),
                c => tail.strip_prefix(c),
            };
            let Some(next) = next else { return false };
            tail = next;
        }
        tail.is_empty()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_schema() {
        let (name, fields) = parse("QDLAYOUT v1 read 1 10054", 42).unwrap();
        assert_eq!(name, "read_error");
        assert!(parse("QDLAYOUT v1 terminate 2 3", 42).is_some());
        assert!(parse("QDLAYOUT v1 terminate 1 -1", 42).is_some());
        assert_eq!(
            fields,
            vec![
                ("child_pid", 42),
                ("reset", 1),
                ("kind", 1),
                ("os_error", 10054)
            ]
        );
        assert!(parse("QDLAYOUT v1 stream 15000 12 0 25 0 -1 0", 42).is_some());
        assert!(parse("QDLAYOUT v1 present 2 0 15111 0 -1 0 0", 42).is_some());
        for bad in [
            "panic file.rs:1",
            "v1 read 15 0",
            "v1 read 1 10054 extra",
            "v1 read 1",
            "v1 present 1 2 0 0 0 0 0",
            "v1 first_present 5",
            "v1 password 123",
            "send count=1 size=(1, 2) caps=1/2 extra",
        ] {
            let line = format!("QDLAYOUT {bad}");
            assert!(parse(&line, 1).is_none() && !legacy(&line));
        }
        assert!(legacy(
            "QDLAYOUT present screen=1 frames=288 elapsed_ms=5000"
        ));
        assert!(legacy(
            "QDLAYOUT monitors count=2 matches=true current=(100, 200)"
        ));
    }
}
