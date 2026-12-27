//! 登录之后只接收受限的布局与传输控制消息，两个操作独立确认。
use crate::workspace::{Change, SessionViews};
use anyhow::{ensure, Result};
use tokio::io::{AsyncBufRead, AsyncWrite, AsyncWriteExt, Lines};
use tokio::time::{timeout, Duration};

pub(super) fn valid_layout(layout: &str) -> bool {
    if layout.is_empty() || layout.len() > 128 {
        return false;
    }
    let (mut width, mut height) = (0u64, 0u64);
    for (index, spec) in layout.split(',').enumerate() {
        if index >= 4 {
            return false;
        }
        let Some((size, percent)) = spec.split_once('@') else {
            return false;
        };
        let Some((w, h)) = size.split_once('x') else {
            return false;
        };
        if ![w, h, percent]
            .iter()
            .all(|v| v.bytes().all(|c| c.is_ascii_digit()))
        {
            return false;
        }
        let (Ok(w), Ok(h), Ok(scale)) =
            (w.parse::<u64>(), h.parse::<u64>(), percent.parse::<u64>())
        else {
            return false;
        };
        if !(640..=7680).contains(&w)
            || w % 2 != 0
            || !(480..=4320).contains(&h)
            || !(100..=500).contains(&scale)
        {
            return false;
        }
        width += w;
        height = height.max(h);
    }
    width <= 16384 && width * height <= 32 * 1024 * 1024
}

pub(super) enum End {
    Closed,
    Eof,
    Network,
}

pub(super) async fn monitor(
    view: &mut SessionViews,
    pipe: &mut (impl AsyncWrite + Unpin),
    lines: &mut Lines<impl AsyncBufRead + Unpin>,
    confirmed: &mut String,
) -> Result<End> {
    let mut pending = false;
    loop {
        tokio::select! {
            biased;
            event=lines.next_line()=>{
                let Some(line)=event? else{return Ok(End::Eof)};
                if line == "QUICKRDP_NETWORK" {return Ok(End::Network)}
                #[cfg(all(windows, feature = "tauri-workspace"))]
                if let Some(raw)=line.strip_prefix("QUICKRDP_TRANSFER "){
                    view.transfer(raw);
                    continue;
                }
                if let Some(layout)=line.strip_prefix("QUICKRDP_LAYOUT "){
                    ensure!(valid_layout(layout),"引擎返回了无效布局");
                    view.update(Some(layout.into()),None)?;
                    *confirmed=layout.to_owned();
                    pending=false;
                }else if let Some(error)=line.strip_prefix("QUICKRDP_ERROR "){
                    view.update(None,Some(error.chars().take(180).collect()))?;
                    pending=false;
                }
            }
            change=view.next_change()=>{
                let layout = match change? {
                    None => return Ok(End::Closed),
                    Some(Change::Resize(layout)) => layout,
                    #[cfg(all(windows, feature = "tauri-workspace"))]
                    Some(Change::CancelTransfer(id)) => {
                        let msg = format!("CANCEL_TRANSFER {id}\n");
                        timeout(Duration::from_secs(3),pipe.write_all(msg.as_bytes())).await??;
                        continue;
                    }
                };
                if !valid_layout(&layout){
                    view.update(None,Some("屏幕布局超出可用范围".into()))?;
                    continue;
                }
                if pending {continue}
                let msg=format!("LAYOUT {layout}\n");
                timeout(Duration::from_secs(3),pipe.write_all(msg.as_bytes())).await??;
                pending=true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(windows, feature = "tauri-workspace"))]
    #[tokio::test]
    async fn cancel_while_resizing_keeps_the_layout_pending() {
        use tokio::io::{duplex, AsyncBufReadExt, BufReader};
        let mut view = SessionViews::simulated(vec![
            Change::Resize("1280x720@100".into()),
            Change::CancelTransfer(17),
            Change::Resize("1024x768@100".into()),
        ]);
        let (reader, mut writer) = duplex(256);
        writer
            .write_all(b"QUICKRDP_TRANSFER 17 down running 0 ? 2\nQUICKRDP_TRANSFER bad\n")
            .await
            .unwrap();
        let mut lines = BufReader::new(reader).lines();
        let mut pipe = Vec::new();
        let mut confirmed = "1920x1080@100".to_owned();
        let end = monitor(&mut view, &mut pipe, &mut lines, &mut confirmed)
            .await
            .unwrap();
        assert!(matches!(end, End::Closed));
        assert_eq!(confirmed, "1920x1080@100");
        assert_eq!(pipe, b"LAYOUT 1280x720@100\nCANCEL_TRANSFER 17\n");
    }

    #[test]
    fn layout_limits_and_line_framing() {
        assert!(valid_layout("1920x1080@125,1280x720@100"));
        assert!(valid_layout(
            "2560x1440@150,1280x720@100,1080x1920@150,1920x1080@125"
        ));
        for text in [
            "",
            "1920x1080@100\n",
            "1921x1080@125",
            "800x600@20",
            "800x600@100,",
            "800x600@100,800x600@100,800x600@100,800x600@100,800x600@100",
            "7680x4320@125,640x480@100",
            "800x600@125\nLAYOUT 640x480@100",
        ] {
            assert!(!valid_layout(text));
        }
    }
}
