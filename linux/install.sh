#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
INSTALL_DIR="$HOME/.local/lib/quickdesk"
BIN_DIR="$HOME/.local/bin"
SERVICE_DIR="$HOME/.config/systemd/user"
IMPORT_CFG=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --import-config)
            IMPORT_CFG="${2:-}"
            shift 2
            ;;
        *)
            shift
            ;;
    esac
done

mkdir -p "$INSTALL_DIR" "$BIN_DIR" "$SERVICE_DIR"
cp -f "$SCRIPT_DIR/quickdesk-linux-agent" "$INSTALL_DIR/quickdesk-linux-agent"
cp -f "$SCRIPT_DIR/quickdesk-linux-host" "$INSTALL_DIR/quickdesk-linux-host"
chmod 755 "$INSTALL_DIR/quickdesk-linux-agent" "$INSTALL_DIR/quickdesk-linux-host"
ln -sf "$INSTALL_DIR/quickdesk-linux-agent" "$BIN_DIR/quickdesk-linux-agent"

if [[ -n "$IMPORT_CFG" && -f "$IMPORT_CFG" ]]; then
    timeout 2 "$INSTALL_DIR/quickdesk-linux-agent" --import-config "$IMPORT_CFG" >/dev/null 2>&1 || true
fi

cat > "$SERVICE_DIR/quickdesk-linux-agent.service" << "EOF"
[Unit]
Description=QuickDesk Linux QuickView Host Agent
After=network-online.target

[Service]
Type=simple
ExecStart=%h/.local/lib/quickdesk/quickdesk-linux-agent
Restart=always
RestartSec=3

[Install]
WantedBy=default.target
EOF

if command -v systemctl >/dev/null 2>&1 && systemctl --user status >/dev/null 2>&1; then
    systemctl --user daemon-reload
    systemctl --user enable --now quickdesk-linux-agent.service
    echo "Service started: quickdesk-linux-agent.service"
else
    echo "Installed binaries to $INSTALL_DIR"
    echo "Start manually or enable user systemd: systemctl --user enable --now quickdesk-linux-agent.service"
fi

echo "Usage:"
echo "  $BIN_DIR/quickdesk-linux-agent --status"
echo "  $BIN_DIR/quickdesk-linux-agent --pair-code"
