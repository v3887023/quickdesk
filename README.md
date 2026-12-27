# QuickDesk

Lightweight RustDesk-compatible remote desktop launcher & TCP tunnel built with Tauri v2, Rust, React, and TypeScript.

## Features

- **Fast Remote Launch**: Connect via Windows RDP, macOS Screen Sharing (VNC), SSH, or native RustDesk with isolated per-device loopback slots.
- **One-Click Pairing**: Built-in QuickDesk Host Agent with 6-digit pairing codes (`QD-<ID>-<CODE>`) and clipboard auto-recognition.
- **Modern Desktop UI**: Frameless window, light & neutral-gray dark themes, device grouping, window geometry persistence, and a custom tray popup menu.
- **Auto-Updater**: Built-in GitHub Releases update checker with one-click download and self-replacement.

See the [Windows installation, upgrade and desktop sharing guide](docs/windows-release.md).

## Development

```bash
# Install frontend dependencies & build UI
cd ui
pnpm install
pnpm build

# Run Rust tests & build release binary
cd ..
cargo test
pwsh -NoProfile -File scripts/package-windows.ps1
```
