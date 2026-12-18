#!/system/bin/sh
MODDIR="${0%/*}"
BIN="$MODDIR/bin/rdpsd"
CFG="/data/adb/rdpsd/rdpsd.toml"

# Wait for Android boot completion so SurfaceFlinger / DisplayManager / Wi-Fi are ready.
while [ "$(getprop sys.boot_completed)" != "1" ]; do
  sleep 2
done

if [ -x "$BIN" ]; then
  "$BIN" --boot-start --config "$CFG" >/dev/null 2>&1
fi
