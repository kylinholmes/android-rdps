param(
    [string]$AvdName = "rdps-api36",
    [int]$EmuPort = 5566,
    [int]$HostRdpPort = 13389,
    [string]$Username = "android",
    [string]$Password = "EmuRdpPass#2026",
    [ValidateSet("client", "device")]
    [string]$CanvasMode = "device",
    [switch]$ShowEmulatorWindow,
    [switch]$LaunchMstsc
)

$ErrorActionPreference = "Stop"

$sdkRoot = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "D:\Scoop\apps\android-clt\current" }
$env:ANDROID_HOME = $sdkRoot
$env:ANDROID_SDK_ROOT = $sdkRoot
$env:ANDROID_AVD_HOME = "D:\Android\avd"

$adb = Join-Path $sdkRoot "platform-tools\adb.exe"
$emulator = Join-Path $sdkRoot "emulator\emulator.exe"
$serial = "emulator-$EmuPort"

$repoRoot = Resolve-Path "$PSScriptRoot\.."
$rdpsdBin = Join-Path $repoRoot "build\android\x86_64\rdpsd"
$helperDex = Join-Path $repoRoot "build\android\rdps-helper.dex"

if (-not (Test-Path $rdpsdBin) -or -not (Test-Path $helperDex)) {
    throw "Missing Android build artifacts; run scripts\build-android.ps1 first."
}

$emuArgs = @(
    "-avd", $AvdName,
    "-port", "$EmuPort",
    "-no-audio",
    "-no-boot-anim",
    "-no-snapshot-save",
    "-gpu", "auto"
)
if (-not $ShowEmulatorWindow) {
    $emuArgs += "-no-window"
}

Write-Host "Starting Android emulator '$AvdName' ($serial)..."
$emuProc = Start-Process -FilePath $emulator -ArgumentList $emuArgs -PassThru

& $adb start-server | Out-Null
Write-Host "Waiting for $serial boot completion..."
$deadline = (Get-Date).AddSeconds(150)
$booted = $false
while ((Get-Date) -lt $deadline) {
    if ($emuProc.HasExited) {
        throw "Emulator exited prematurely with code $($emuProc.ExitCode)"
    }
    $prop = & $adb -s $serial shell getprop sys.boot_completed 2>$null
    if ($LASTEXITCODE -eq 0 -and $prop -and $prop.Trim() -eq "1") {
        $booted = $true
        break
    }
    Start-Sleep -Seconds 2
}
if (-not $booted) {
    throw "Timed out waiting for $AvdName boot"
}

& $adb -s $serial root | Out-Null
Start-Sleep -Seconds 2
& $adb -s $serial wait-for-device
& $adb -s $serial shell "input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard" 2>$null | Out-Null

& $adb -s $serial shell "/data/adb/modules/rdpsd/bin/rdpsd --stop --config /data/adb/rdpsd/rdpsd.toml 2>/dev/null; pkill -TERM rdpsd 2>/dev/null; pkill -TERM rdps-helper 2>/dev/null; sleep 1; pkill -9 rdpsd 2>/dev/null; pkill -9 rdps-helper 2>/dev/null; rm -f /data/adb/rdpsd/rdpsd.log; mkdir -p /data/adb/modules/rdpsd/bin /data/adb/rdpsd && chmod 0700 /data/adb /data/adb/rdpsd"
& $adb -s $serial push $rdpsdBin "/data/adb/modules/rdpsd/bin/rdpsd" | Out-Null
& $adb -s $serial push $helperDex "/data/adb/modules/rdpsd/bin/rdps-helper.dex" | Out-Null
& $adb -s $serial shell "chmod 0755 /data/adb/modules/rdpsd/bin/rdpsd && chmod 0644 /data/adb/modules/rdpsd/bin/rdps-helper.dex"

& $adb -s $serial shell "printf '$Password\n' | /data/adb/modules/rdpsd/bin/rdpsd --set-password --user $Username --set-canvas-mode $CanvasMode --config /data/adb/rdpsd/rdpsd.toml"
& $adb -s $serial shell "/data/adb/modules/rdpsd/bin/rdpsd --daemon --config /data/adb/rdpsd/rdpsd.toml"
& $adb -s $serial forward "tcp:$HostRdpPort" "tcp:3389" | Out-Null

$rdpFile = Join-Path $repoRoot "build\android-rdps.rdp"
@"
full address:s:127.0.0.1:$HostRdpPort
username:s:$Username
keyboardhook:i:2
smart sizing:i:1
desktopwidth:i:1280
desktopheight:i:720
screen mode id:i:1
"@ | Set-Content -Path $rdpFile -Encoding ASCII

Write-Host ""
Write-Host "============================================================="
Write-Host " rdpsd (Mode 1: GPU -> Surface -> MediaCodec H.264 -> RDPGFX)"
Write-Host "============================================================="
Write-Host " RDP Endpoint : 127.0.0.1:$HostRdpPort"
Write-Host " RDP Profile  : $rdpFile (keyboardhook:i:2 -> Win/Alt forwarded even windowed)"
Write-Host " Username     : $Username"
Write-Host " Password     : $Password"
Write-Host " Canvas Mode  : $CanvasMode (client = fit client window; device = tight device window)"
Write-Host " Shortcuts    : Esc / Alt+Left / F1 / MouseBack = Back"
Write-Host "                Win / Ctrl+Alt+H / Alt+Home / F2 = Home"
Write-Host "                Menu / Ctrl+Alt+Tab / Alt+Up / F3 = Recents"
Write-Host "                Ctrl+Alt+Shift+R / F4 = Rotate Portrait/Landscape"
Write-Host "============================================================="
Write-Host "Press Enter in this terminal when finished to stop emulator..."

if ($LaunchMstsc) {
    Start-Process "mstsc.exe" -ArgumentList "`"$rdpFile`""
}

try {
    [void](Read-Host)
} finally {
    & $adb -s $serial forward --remove "tcp:$HostRdpPort" 2>$null | Out-Null
    & $adb -s $serial emu kill 2>$null | Out-Null
}
