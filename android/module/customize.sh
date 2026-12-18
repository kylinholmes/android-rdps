#!/system/bin/sh
SKIPUNZIP=0

ui_print "- Detecting device ABI ($ARCH)..."
case "$ARCH" in
  arm64)
    ABI_DIR="arm64-v8a"
    ;;
  x64)
    ABI_DIR="x86_64"
    ;;
  *)
    abort "! Unsupported architecture: $ARCH (requires arm64-v8a or x86_64)"
    ;;
esac

ui_print "- Installing rdpsd ($ABI_DIR) and rdps-helper.dex..."
mkdir -p "$MODPATH/bin"
if [ ! -f "$MODPATH/files/$ABI_DIR/rdpsd" ]; then
  abort "! Missing binary files/$ABI_DIR/rdpsd in module zip"
fi

mv -f "$MODPATH/files/$ABI_DIR/rdpsd" "$MODPATH/bin/rdpsd"
mv -f "$MODPATH/files/rdps-helper.dex" "$MODPATH/bin/rdps-helper.dex"

set_perm_recursive "$MODPATH/bin" 0 0 0755 0755
chmod 0644 "$MODPATH/bin/rdps-helper.dex"

mkdir -p /data/adb/rdpsd/tls
chmod 0700 /data/adb/rdpsd /data/adb/rdpsd/tls

if [ -f "$MODPATH/files/rdps-manager.apk" ]; then
  ui_print "- Installing Android RDPS Manager App..."
  pm install -r "$MODPATH/files/rdps-manager.apk" >/dev/null 2>&1 || \
    ui_print "! pm install skipped; APK kept at $MODPATH/files/rdps-manager.apk"
fi

ui_print "- Android RDPS installed. Open 'Android RDPS' app or click Module Action to configure."
