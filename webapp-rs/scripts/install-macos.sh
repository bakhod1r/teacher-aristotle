#!/usr/bin/env bash
# Builds the web studio, installs the binary under ~/.teacher-aristotle/bin and (re)starts it as
# a LaunchAgent on http://127.0.0.1:3847. Safe to run again after every update.
set -euo pipefail

cd "$(dirname "$0")/.."
LABEL="com.teacher-aristotle.web"
PORT="${TEACHER_ARISTOTLE_PORT:-3847}"
HOME_DIR="$HOME/.teacher-aristotle"
BIN="$HOME_DIR/bin/teacher-aristotle-web"
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"

cargo build --release
mkdir -p "$HOME_DIR/bin" "$HOME_DIR/logs" "$HOME/Library/LaunchAgents"

# Replace by rename: overwriting a running binary in place can get it killed on Apple silicon.
cp target/release/teacher-aristotle-web "$BIN.new"
mv -f "$BIN.new" "$BIN"

cat > "$PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$LABEL</string>
  <key>ProgramArguments</key>
  <array>
    <string>$BIN</string>
    <string>--host</string><string>127.0.0.1</string>
    <string>--port</string><string>$PORT</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict><key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
  <key>ThrottleInterval</key><integer>30</integer>
  <key>ProcessType</key><string>Background</string>
  <key>StandardOutPath</key><string>$HOME_DIR/logs/web.log</string>
  <key>StandardErrorPath</key><string>$HOME_DIR/logs/web.log</string>
</dict>
</plist>
PLIST

DOMAIN="gui/$(id -u)"
# Reload the job so a changed plist (port, paths) takes effect.
if launchctl print "$DOMAIN/$LABEL" >/dev/null 2>&1; then
  launchctl bootout "$DOMAIN/$LABEL" || true
  for _ in $(seq 1 25); do launchctl print "$DOMAIN/$LABEL" >/dev/null 2>&1 || break; sleep 0.2; done
fi
launchctl bootstrap "$DOMAIN" "$PLIST"

for _ in $(seq 1 50); do
  if curl -fs "http://127.0.0.1:$PORT/api/health" >/dev/null 2>&1; then
    URL="http://teacher-aristotle.localhost:$PORT"
    echo "Teacher Aristotle is running at $URL"
    # Opening it once puts it in the browser history, so typing "teacher" finds it later.
    [ "${TEACHER_ARISTOTLE_NO_OPEN:-0}" = 1 ] || open "$URL" || true
    exit 0
  fi
  sleep 0.2
done
echo "The app did not answer on port $PORT. See $HOME_DIR/logs/web.log" >&2
exit 1
