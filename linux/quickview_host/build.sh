#!/usr/bin/env bash
set -euo pipefail

OUT_DIR="${1:-$(pwd)}"
mkdir -p "$OUT_DIR"
SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

g++ -O2 -std=c++17 -Wall -Wextra -Wno-unused-parameter -pthread \
    "$SRC_DIR/QuickViewLinuxHost.cpp" \
    -o "$OUT_DIR/quickdesk-linux-host" \
    -ldl

chmod 755 "$OUT_DIR/quickdesk-linux-host"
echo "Built $OUT_DIR/quickdesk-linux-host"
