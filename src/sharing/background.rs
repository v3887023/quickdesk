//! Session 0 owns the authenticated relay. Only the interactive user runs
//! the consent dialog and Windows Desktop Sharing; no handles are inherited.
use anyhow::{ensure, Context, Result};
use std::{
    ffi::OsStr,
    io,
    mem::{size_of, zeroed},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    ptr::{null, null_mut},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::windows::named_pipe::{NamedPipeServer, ServerOptions},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES,
    },
    System::{
        Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock},
        Pipes::GetNamedPipeClientProcessId,
        RemoteDesktop::*,
        Threading::{CreateProcessAsUserW, CREATE_UNICODE_ENVIRONMENT, STARTUPINFOW},
    },
};

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

pub fn in_service_session() -> Result<bool> {
    let mut id = 0;
    unsafe {
        check(ProcessIdToSessionId(std::process::id(), &mut id))?;
    }
    Ok(id == 0)
}

fn only_desktop(mut sessions: impl Iterator<Item = u32>) -> Result<u32> {
    let id = sessions
        .next()
        .context("没有活动的远程桌面，请先用第一台主控登录")?;
    ensure!(
        sessions.next().is_none(),
        "有多个活动远程桌面，无法确定要加入的会话"
    );
    Ok(id)
}

pub(super) fn active_desktop() -> Result<u32> {
    // WTSActive alone also matches the console. Protocol 2 identifies RDP.
    unsafe {
        let (mut rows, mut count) = (null_mut(), 0);
        check(WTSEnumerateSessionsW(
            null_mut(),
            0,
            1,
            &mut rows,
            &mut count,
        ))?;
        let mut ids = Vec::new();
        for i in 0..count as usize {
            let row = &*rows.add(i);
            if row.State != WTSActive || row.SessionId == 0 {
                continue;
            }
            let (mut protocol, mut len) = (null_mut(), 0);
            if WTSQuerySessionInformationW(
                null_mut(),
                row.SessionId,
                WTSClientProtocolType,
                &mut protocol,
                &mut len,
            ) == 0
            {
                WTSFreeMemory(rows.cast());
                anyhow::bail!("无法确定活动远程桌面");
            }
            if len >= 2 && !protocol.is_null() && *protocol == 2 {
                ids.push(row.SessionId);
            }
            WTSFreeMemory(protocol.cast());
        }
        WTSFreeMemory(rows.cast());
        only_desktop(ids.into_iter())
    }
}

fn channel(name: &str) -> Result<NamedPipeServer> {
    // One local instance. Check the exact client PID before disclosing the label.
    let acl = wide("D:P(A;;GA;;;SY)(A;;GRGW;;;IU)");
    unsafe {
        let mut sd = null_mut();
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            acl.as_ptr(),
            1,
            &mut sd,
            null_mut(),
        ))?;
        let mut security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        let pipe = ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .reject_remote_clients(true)
            .create_with_security_attributes_raw(
                format!(r"\\.\pipe\{name}"),
                (&mut security as *mut SECURITY_ATTRIBUTES).cast(),
            );
        LocalFree(sd);
        Ok(pipe?)
    }
}

fn launch(id: u32, name: &str) -> Result<(OwnedHandle, u32)> {
    let path = crate::desktop_components::session_helper()?;
    let exe = wide(&path);
    let cwd = wide(path.parent().context("共享组件路径无效")?);
    let mut args = wide(format!("QuickDeskShare.exe session {name}"));
    let mut desktop = wide(r"winsta0\default");
    unsafe {
        let mut user = null_mut();
        check(WTSQueryUserToken(id, &mut user)).context("无法获取已登录的远程桌面用户")?;
        let user = OwnedHandle::from_raw_handle(user);
        let mut info: STARTUPINFOW = zeroed();
        info.cb = size_of::<STARTUPINFOW>() as u32;
        info.lpDesktop = desktop.as_mut_ptr();
        let mut process = zeroed();
        let mut env = null_mut();
        check(CreateEnvironmentBlock(&mut env, user.as_raw_handle(), 0))?;
        let result = check(CreateProcessAsUserW(
            user.as_raw_handle(),
            exe.as_ptr(),
            args.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_UNICODE_ENVIRONMENT,
            env,
            cwd.as_ptr(),
            &info,
            &mut process,
        ));
        DestroyEnvironmentBlock(env);
        result.context("无法在已登录的桌面启动共享组件")?;
        CloseHandle(process.hThread);
        Ok((
            OwnedHandle::from_raw_handle(process.hProcess),
            process.dwProcessId,
        ))
    }
}

pub async fn offer(request: &str) -> Result<super::Offer> {
    let id = active_desktop()?;
    let name = format!("QuickDesk-{}", uuid::Uuid::new_v4());
    let mut pipe = channel(&name)?;
    let (_process, pid) = launch(id, &name)?;
    tokio::time::timeout(std::time::Duration::from_secs(8), pipe.connect())
        .await
        .context("等待桌面授权窗口超时")??;
    let mut client = 0;
    unsafe {
        check(GetNamedPipeClientProcessId(
            pipe.as_raw_handle(),
            &mut client,
        ))?;
    }
    ensure!(
        client == pid && active_desktop()? == id,
        "活动桌面已改变，请重试"
    );
    pipe.write_all(format!("{request}\n").as_bytes()).await?;
    let mut transport = BufReader::new(pipe);
    let mut line = String::new();
    (&mut transport).take(50000).read_line(&mut line).await?;
    super::check_response(&line)?;
    let ticket = line
        .strip_prefix("READY ")
        .context("无法创建共享邀请")?
        .trim_end();
    super::ticket_parts(ticket)?;
    ensure!(active_desktop()? == id, "活动桌面已改变，请重试");
    // The helper opens the local sharing socket itself. No user-provided
    // destination or port is ever dialled by the SYSTEM process.
    Ok(super::Offer {
        transport: Box::new(transport),
        ticket: ticket.into(),
        child: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_one_active_remote_desktop() {
        assert!(only_desktop(std::iter::empty()).is_err());
        assert!(only_desktop([3, 4].into_iter()).is_err());
        assert_eq!(only_desktop([7].into_iter()).unwrap(), 7);
    }
}
