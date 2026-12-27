use super::{DeviceConfig, Login};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{io, ptr, slice};
use windows_sys::Win32::{
    Foundation::ERROR_NOT_FOUND,
    Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_MAX_CREDENTIAL_BLOB_SIZE,
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    },
};
use zeroize::{Zeroize, Zeroizing};

#[derive(Serialize)]
pub(crate) struct Account {
    pub(crate) username: String,
    pub(crate) domain: String,
}

#[derive(Deserialize)]
pub(super) struct Saved {
    endpoint: String,
    pub(super) username: String,
    pub(super) domain: String,
    pub(super) password: String,
}

impl Drop for Saved {
    fn drop(&mut self) {
        self.password.zeroize();
    }
}

fn target(device_id: &str) -> Vec<u16> {
    let mut hash = Sha256::new();
    hash.update(
        crate::config::config_file_path()
            .as_path()
            .as_os_str()
            .as_encoded_bytes(),
    );
    hash.update([0]);
    hash.update(device_id.as_bytes());
    format!("QuickDesk/QuickRDP/{:x}", hash.finalize())
        .encode_utf16()
        .chain([0])
        .collect()
}

pub(crate) fn endpoint(device: &DeviceConfig) -> String {
    // LAN launches clear the tunnel-only fields before dialing.
    let lan = device.auth_mode == "lan";
    let host = if lan {
        ""
    } else {
        match device.remote_host.trim() {
            "" => "127.0.0.1",
            host => host,
        }
    };
    let identity = (
        device.mode.as_str(),
        device.auth_mode.as_str(),
        device.peer_id.trim(),
        if lan { "" } else { device.peer_pk_b64.trim() },
        host,
        device.remote_port,
    );
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&identity).expect("serialize endpoint"))
    )
}

fn missing(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_NOT_FOUND as i32)
}

pub(super) fn read(device: &DeviceConfig) -> Result<Option<Saved>> {
    let target = target(&device.id);
    let mut raw = ptr::null_mut();
    // SAFETY: target is NUL-terminated. CredReadW returns a single allocation owned by the caller.
    if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) } == 0 {
        let error = io::Error::last_os_error();
        return if missing(&error) {
            Ok(None)
        } else {
            Err(error.into())
        };
    }
    let result = unsafe {
        let record = &*raw;
        let len = record.CredentialBlobSize as usize;
        let blob = record.CredentialBlob;
        let decoded = if !blob.is_null() && len > 0 && len <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize
        {
            let bytes = slice::from_raw_parts_mut(blob, len);
            let decoded = serde_json::from_slice::<Saved>(bytes);
            bytes.zeroize();
            decoded.map(Some)
        } else {
            Ok(None)
        };
        CredFree(raw.cast());
        decoded
    }?;
    Ok(result.filter(|saved| saved.endpoint == endpoint(device)))
}

pub(crate) fn account(device: &DeviceConfig) -> Result<Option<Account>> {
    Ok(read(device)?.map(|saved| Account {
        username: saved.username.clone(),
        domain: saved.domain.clone(),
    }))
}

pub(super) fn save(device: &DeviceConfig, login: &Login) -> Result<()> {
    let mut target = target(&device.id);
    #[derive(Serialize)]
    struct Record<'a> {
        endpoint: String,
        username: &'a str,
        domain: &'a str,
        password: &'a str,
    }
    let mut data = Zeroizing::new(serde_json::to_vec(&Record {
        endpoint: endpoint(device),
        username: &login.username,
        domain: &login.domain,
        password: &login.password,
    })?);
    ensure!(
        data.len() <= CRED_MAX_CREDENTIAL_BLOB_SIZE as usize,
        "登录信息过长"
    );
    // SAFETY: Windows accepts zero for unused CREDENTIALW fields. Buffers outlive CredWriteW.
    let mut record: CREDENTIALW = unsafe { std::mem::zeroed() };
    record.Type = CRED_TYPE_GENERIC;
    record.TargetName = target.as_mut_ptr();
    record.Persist = CRED_PERSIST_LOCAL_MACHINE;
    record.CredentialBlob = data.as_mut_ptr();
    record.CredentialBlobSize = data.len() as u32;
    if unsafe { CredWriteW(&record, 0) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

pub(crate) fn forget(device_id: &str) -> Result<()> {
    let target = target(device_id);
    // SAFETY: target is NUL-terminated and confined to this QuickDesk profile.
    if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let error = io::Error::last_os_error();
        if !missing(&error) {
            return Err(error.into());
        }
    }
    Ok(())
}
