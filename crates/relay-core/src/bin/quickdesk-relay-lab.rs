use anyhow::{bail, Context, Result};
use quickdesk_relay_core::invitation;
use std::{env, fs, io::Write, path::Path, time::Duration};

fn write_new(path: &str, data: &[u8]) -> Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?
        .write_all(data)?;
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [command, server, host, controller] if command == "prepare" => {
            let server = serde_json::from_slice(&fs::read(server)?)?;
            let (host_config, controller_config) = quickdesk_relay_core::provision(server)?;
            write_new(host, &serde_json::to_vec(&host_config)?)?;
            write_new(controller, &serde_json::to_vec(&controller_config)?)?;
        }
        [command, path] if command == "serve" => {
            let host = serde_json::from_slice(&fs::read(path)?)
                .context("reading isolated relay host config")?;
            quickdesk_relay_core::serve(host, Duration::from_secs(24 * 60 * 60))?;
        }
        [command, server, port, issuer, token] if command == "issue" => {
            let server = serde_json::from_slice(&fs::read(server)?)?;
            let (state, invitation) = invitation::issue(server, port.parse()?)?;
            write_new(issuer, &serde_json::to_vec(&state)?)?;
            write_new(token, invitation.as_bytes())?;
        }
        [command, issuer, profile] if command == "serve-invite" => {
            let state = serde_json::from_slice(&fs::read(issuer)?)?;
            fs::remove_file(issuer).context("Retiring the issuer startup file")?;
            let result = invitation::serve(state, Path::new(profile));
            match fs::remove_file(profile) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error).context("Cleaning up the invitation profile"),
            }
            result?;
        }
        _ => bail!("usage: quickdesk-relay-lab prepare SERVER HOST CONTROLLER | serve HOST | issue SERVER PORT ISSUER TOKEN | serve-invite ISSUER PROFILE"),
    }
    Ok(())
}
