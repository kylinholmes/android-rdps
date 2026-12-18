#!/system/bin/sh
MODDIR="${0%/*}"
BIN="$MODDIR/bin/rdpsd"
CFG="/data/adb/rdpsd/rdpsd.toml"

if [ -x "$BIN" ]; then
  "$BIN" --stop --config "$CFG" >/dev/null 2>&1 || true
fi
pm uninstall com.androidrdps.manager >/dev/null 2>&1 || true
