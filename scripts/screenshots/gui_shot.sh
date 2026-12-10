#!/bin/bash
# A screenshot of the desktop window on fictional data, title bar and sidebar material included.
#
#   scripts/screenshots/gui_shot.sh DEMO_DIR OUT.png [VAR=value ...]
#
# DEMO_DIR is made by demo.py and gui_demo.py. The VARs are the SESSIFT_GUI_* switches in
# gui/README.md (SESSIFT_GUI_ROW=1 SESSIFT_GUI_END=1 ...). Only the app's own window is captured,
# by its window number; it floats on top without taking the keyboard or the mouse, so whatever
# is being done meanwhile goes on undisturbed.
set -euo pipefail

DIR=$1
OUT=$2
shift 2
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
BIN=${SESSIFT_GUI_BIN:-$ROOT/target/release/sessift-gui}
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

env HOME="$DIR/local/home" SESSIFT_HOME="$DIR/local/sessift" \
    SESSIFT_GUI_SHOT="$TMP/egui.png" SESSIFT_GUI_HOLD=4 "$@" "$BIN" 2>"$TMP/log" &
PID=$!
for _ in $(seq 1 600); do
    grep -q '^window ' "$TMP/log" && break
    sleep 0.1
done
sleep 0.5

# The process's largest window (the menu bar strip is a window of its own).
ID=$(osascript -l JavaScript - "$PID" <<'EOF'
ObjC.import('CoreGraphics');
function run(argv) {
  const pid = parseInt(argv[0]);
  const list = ObjC.deepUnwrap(ObjC.castRefToObject(
    $.CGWindowListCopyWindowInfo($.kCGWindowListOptionAll, 0)));
  let best = null;
  for (const w of list) {
    const b = w.kCGWindowBounds;
    if (w.kCGWindowOwnerPID !== pid || b.Height < 200) continue;
    if (!best || b.Width * b.Height > best.area) best = { id: w.kCGWindowNumber, area: b.Width * b.Height };
  }
  return best ? String(best.id) : '';
}
EOF
)
if [ -z "$ID" ]; then
    echo "no window found" >&2
    cat "$TMP/log" >&2
    exit 1
fi
screencapture -x -o -l"$ID" "$OUT"
wait "$PID"
echo "$OUT"
