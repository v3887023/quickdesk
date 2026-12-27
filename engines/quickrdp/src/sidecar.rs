//! 登录凭据使用长度前缀。登录后仅交换显示布局和文件传输状态，任何错误都不得回显原始输入。
use std::ffi::OsString;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};

static ANNOUNCED: AtomicBool = AtomicBool::new(false);

use anyhow::{Result, anyhow, ensure};
use clap::{CommandFactory, FromArgMatches, parser::ValueSource};

use crate::cli::Args;
use crate::screens::{ScreenLayout, ScreenSpec, parse_screen_spec};

const MAX_PASSWORD_BYTES: usize = 4096;
const MAX_LINE_BYTES: u64 = 192;
pub(crate) const MAX_PANELS: usize = 4;

pub fn enabled() -> bool {
    std::env::var_os("QUICKDESK_RDP_SIDECAR").as_deref() == Some("1".as_ref())
}

/// 独立于 CLI 的日志和错误输出，避免打印参数、凭据和底层握手错误。
pub fn run() -> Result<()> {
    std::panic::set_hook(Box::new(|_| eprintln!("QDLAYOUT v1 panic")));
    let input = io::stdin();
    ensure!(!input.is_terminal(), "侧车需要通过管道传入密码");
    let args = parse(std::env::args_os(), input.lock())?;
    crate::app::run_window(&args, true).map_err(|_| anyhow!("QuickRDP 连接或会话失败"))
}

fn parse<I, T>(argv: I, mut input: impl Read) -> Result<Args>
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    // 所有连接参数由父进程显式传入，不能让环境变量覆盖目标、域或凭据。
    let matches = Args::command()
        .mut_args(|arg| arg.env(None::<&str>))
        .mut_arg("password", |arg| arg.required(false).default_value(""))
        .try_get_matches_from(argv)
        .map_err(|_| anyhow!("侧车启动参数无效"))?;
    for id in matches.ids() {
        let name = id.as_str();
        if matches.value_source(name) == Some(ValueSource::CommandLine) {
            ensure!(
                !matches!(name, "password" | "screenshot") && !name.starts_with("relay_"),
                "侧车不接受此启动参数"
            );
        }
    }
    let mut args = Args::from_arg_matches(&matches).map_err(|_| anyhow!("侧车启动参数无效"))?;
    let mut length = [0; 4];
    input
        .read_exact(&mut length)
        .map_err(|_| anyhow!("读取侧车密码长度失败"))?;
    let size = u32::from_le_bytes(length) as usize;
    ensure!((1..=MAX_PASSWORD_BYTES).contains(&size), "侧车密码长度无效");
    let mut bytes = vec![0; size];
    input
        .read_exact(&mut bytes)
        .map_err(|_| anyhow!("读取侧车密码失败"))?;
    ensure!(
        !bytes.iter().any(|b| matches!(b, 0 | b'\r' | b'\n')),
        "侧车密码格式无效"
    );
    // 不做 trim，保留合法的首尾空格。
    args.password = String::from_utf8(bytes).map_err(|_| anyhow!("侧车密码编码无效"))?;
    Ok(args)
}

fn specs(screens: &[ScreenSpec]) -> String {
    screens
        .iter()
        .map(|s| format!("{}x{}@{}", s.width, s.height, s.scale))
        .collect::<Vec<_>>()
        .join(",")
}

fn send(kind: &str, value: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{kind} {value}")?;
    out.flush()
}

pub(crate) fn ready(screens: &[ScreenSpec]) -> io::Result<()> {
    send("QUICKRDP_READY", &specs(screens))?;
    ANNOUNCED.store(true, Ordering::Release);
    Ok(())
}

#[cfg(windows)]
pub(crate) fn announced() -> bool {
    ANNOUNCED.load(Ordering::Acquire)
}

#[cfg(windows)]
pub(crate) fn transfer(fields: &str) {
    let _ = send("QUICKRDP_TRANSFER", fields);
}

pub(crate) fn network_lost() -> io::Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "QUICKRDP_NETWORK")?;
    out.flush()
}

pub(crate) fn applied(screens: &[ScreenSpec]) -> io::Result<()> {
    send("QUICKRDP_LAYOUT", &specs(screens))
}

pub(crate) fn rejected(reason: &str) -> io::Result<()> {
    let safe: String = reason
        .chars()
        .filter(|c| !c.is_control())
        .take(160)
        .collect();
    send("QUICKRDP_ERROR", &safe)
}

fn parse_layout(line: &[u8]) -> Option<Vec<ScreenSpec>> {
    let raw = std::str::from_utf8(line).ok()?.strip_suffix('\n')?;
    let layout = raw
        .strip_suffix('\r')
        .unwrap_or(raw)
        .strip_prefix("LAYOUT ")?;
    let screens = layout
        .split(',')
        .map(|spec| parse_screen_spec(spec).ok())
        .collect::<Option<Vec<_>>>()?;
    if screens.len() > MAX_PANELS
        || screens.iter().any(|s| s.width % 2 != 0)
        || specs(&screens) != layout
        || ScreenLayout::from_specs(&screens).is_err()
    {
        return None;
    }
    Some(screens)
}

pub(crate) enum Command {
    Layout(Vec<ScreenSpec>),
    Cancel(u64),
}

fn command(line: &[u8]) -> Option<Command> {
    if let Some(raw) = line.strip_prefix(b"CANCEL_TRANSFER ") {
        let digits = std::str::from_utf8(raw.strip_suffix(b"\n")?).ok()?;
        let digits = digits.strip_suffix('\r').unwrap_or(digits);
        let id = digits.parse::<u64>().ok()?;
        return (id > 0 && id.to_string() == digits).then_some(Command::Cancel(id));
    }
    parse_layout(line).map(Command::Layout)
}

// 只有本线程会阻塞在 stdin。管道由主程序拥有，连接关闭时不等待它的 EOF。
pub(crate) fn commands() -> io::Result<Receiver<Command>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("quickdesk-layout".into())
        .spawn(move || {
            let mut input = io::stdin().lock();
            let mut line = Vec::new();
            loop {
                line.clear();
                match input
                    .by_ref()
                    .take(MAX_LINE_BYTES)
                    .read_until(b'\n', &mut line)
                {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                if !line.ends_with(b"\n") {
                    let _ = rejected("显示设置消息过长或不完整");
                    if input.skip_until(b'\n').is_err() {
                        break;
                    }
                    continue;
                }
                if let Some(cmd) = command(&line) {
                    if tx.send(cmd).is_err() {
                        break;
                    }
                } else if !line.starts_with(b"CANCEL_TRANSFER")
                    && rejected("屏幕数量、分辨率或缩放无效").is_err()
                {
                    break;
                }
            }
        })?;
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_is_one_positive_decimal_identifier() {
        assert!(matches!(
            command(b"CANCEL_TRANSFER 23\r\n"),
            Some(Command::Cancel(23))
        ));
        for text in [
            "0",
            "-1",
            "01",
            "+1",
            "1 2",
            "18446744073709551616",
            "1\nLAYOUT 640x480@100",
        ] {
            assert!(command(format!("CANCEL_TRANSFER {text}\n").as_bytes()).is_none());
        }
        assert!(command(b"CANCEL_TRANSFER 1").is_none());
    }

    const BASE: [&str; 4] = ["quickrdp", "127.0.0.1", "-u", "test"];

    fn framed(data: &[u8]) -> Vec<u8> {
        [&(data.len() as u32).to_le_bytes()[..], data].concat()
    }

    #[test]
    fn sidecar_accepts_raw_utf8_and_screen_options() {
        let args = parse(
            BASE.into_iter()
                .chain(["-d", "LAB", "--screen", "1920x1080@125", "--log", "warn"]),
            &framed("  测试  ".as_bytes())[..],
        )
        .unwrap();
        assert_eq!(args.password, "  测试  ");
        assert_eq!(args.domain.as_deref(), Some("LAB"));
        assert_eq!(args.screen.len(), 1);
        assert_eq!(args.log, "warn");
        assert!(parse(BASE, &framed(&vec![b'a'; MAX_PASSWORD_BYTES])[..]).is_ok());
    }

    #[test]
    fn sidecar_refuses_invalid_passwords() {
        for bad in [
            &b""[..],
            b"x\r",
            b"x\n",
            b"x\0",
            b"\xff",
            &[b'x'; MAX_PASSWORD_BYTES + 1],
        ] {
            assert!(parse(BASE, &framed(bad)[..]).is_err());
        }
        assert!(parse(BASE, &[2, 0, 0, 0, 66][..]).is_err());
        assert!(parse(BASE, &u32::MAX.to_le_bytes()[..]).is_err());
    }

    #[test]
    fn login_leaves_the_first_layout_command_intact() {
        let command = b"LAYOUT 1920x1080@125,1280x720@100\r\n";
        let data = [&framed(b"test")[..], &command[..]].concat();
        let mut pipe = &data[..];
        assert_eq!(parse(BASE, &mut pipe).unwrap().password, "test");
        assert_eq!(pipe, command);
        assert_eq!(
            specs(&parse_layout(pipe).unwrap()),
            "1920x1080@125,1280x720@100"
        );
    }

    #[test]
    fn only_bounded_numeric_layouts_are_accepted() {
        for line in [
            "LAYOUT 1920x1080@100",
            "LAYOUT 1920x1080@auto\n",
            "LAYOUT 1921x1080@100\n",
            "LAYOUT 1920x1080@20\n",
            "LAYOUT 1920x1080@100,1920x1080@100,1920x1080@100,1920x1080@100,1920x1080@100\n",
            "LAUNCH 1920x1080@100\n",
        ] {
            assert!(parse_layout(line.as_bytes()).is_none());
        }
    }

    #[test]
    fn sidecar_refuses_cli_credentials_relay_and_noninteractive_modes() {
        for arg in [
            "--password=secret",
            "-psecret",
            "--screenshot=x.png",
            "--relay-config=x",
            "--relay-password=secret",
            "--relay-peer=999",
            "--relay-force",
            "--help",
            "--version",
        ] {
            let err = parse(BASE.into_iter().chain([arg]), &framed(b"secret")[..]).unwrap_err();
            assert!(!format!("{err:#}").contains("secret"));
        }
    }
}
