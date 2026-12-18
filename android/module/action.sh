#!/system/bin/sh
MODDIR="${0%/*}"
BIN="$MODDIR/bin/rdpsd"
CFG="/data/adb/rdpsd/rdpsd.toml"

echo "=== Android RDPS Status ==="
if [ -x "$BIN" ]; then
  "$BIN" --status --config "$CFG"
else
  echo "rdpsd binary not found at $BIN"
fi

# Launch Kotlin companion app if installed
if pm list packages com.androidrdps.manager 2>/dev/null | grep -q "com.androidrdps.manager"; then
  am start -n com.androidrdps.manager/.MainActivity >/dev/null 2>&1 &
  echo "Launched Android RDPS Manager app."
fi
