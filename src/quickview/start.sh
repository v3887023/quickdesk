# 仅由受信任的 SSH 会话启动。每个连接使用私有目录和一次性令牌。
set -eu
umask 077
app="${QUICKDESK_HOST_APP:-}"
if [ -z "$app" ]; then
  for candidate in "$HOME/Applications/QuickDesk.app" "/Applications/QuickDesk.app" "$HOME/Applications/QuickDesk Host.app"; do
    if [ -x "$candidate/Contents/Helpers/QuickDeskCursor" ]; then
      app=$candidate
      break
    fi
  done
fi
test -n "$app" && test -x "$app/Contents/Helpers/QuickDeskCursor" || { echo missing; exit 1; }
dir=$(mktemp -d /tmp/quickview.XXXXXXXX)
trap 'touch "$dir/stop"' EXIT
touch "$dir/pulse"
set -- "$dir" desktop
if [ -x "$app/Contents/MacOS/QuickDesk" ]; then
  open -g -n "$app" --args --host "$@"
elif [ -x "$app/Contents/MacOS/QuickDeskHost" ]; then
  open -g -n "$app" --args "$@"
else
  echo missing
  exit 1
fi
i=0
while [ ! -s "$dir/ready" ]; do
  if [ -s "$dir/host.log" ] && grep -Eq '^screen=0|accessibility=0' "$dir/host.log"; then
    echo permission
    exit 1
  fi
  if [ -s "$dir/host.log" ] && grep -qx disabled "$dir/host.log"; then
    echo disabled
    exit 1
  fi
  i=$((i+1))
  [ "$i" -lt 100 ] || exit 1
  sleep 0.1
done
grep -q '^screen=1 accessibility=1' "$dir/host.log" || { echo permission; exit 1; }
printf '%s ' "$dir"
cat "$dir/ready"
while IFS= read -r pulse; do
  [ "$pulse" = "alive" ] || break
  touch "$dir/pulse"
done
