param(
    [string]$Serial = "",
    [string]$Username = "android",
    [string]$Password = "RdpsNoRoot#2026",
    [ValidateSet("device", "client")]
    [string]$CanvasMode = "device",
    [int]$HostRdpPort = 13389
)

$ErrorActionPreference = "Stop"

$sdkRoot = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "D:\Scoop\apps\android-clt\current" }
$adb = Join-Path $sdkRoot "platform-tools\adb.exe"
$adbArgs = if ($Serial) { @("-s", $Serial) } else { @() }

$repoRoot = Resolve-Path "$PSScriptRoot\.."
$abi = (& $adb @adbArgs shell getprop ro.product.cpu.abi).Trim()
$rdpsdBin = if ($abi -like "arm64*") {
    Join-Path $repoRoot "build\android\arm64-v8a\rdpsd"
} elseif ($abi -like "x86_64*") {
    Join-Path $repoRoot "build\android\x86_64\rdpsd"
} else {
    throw "Unsupported device ABI: $abi (expected arm64-v8a or x86_64)"
}
$helperDex = Join-Path $repoRoot "build\android\rdps-helper.dex"
$managerApk = Join-Path $repoRoot "build\android\rdps-manager.apk"

if (-not (Test-Path $rdpsdBin) -or -not (Test-Path $helperDex)) {
    throw "Missing build artifacts; run scripts\build-android.ps1 first."
}

$baseDir = "/data/local/tmp/rdpsd"
$cfgPath = "$baseDir/rdpsd.toml"

Write-Host "Deploying No-Root (UID 2000 shell) Android RDPS ($abi) to $baseDir..."
& $adb @adbArgs shell "$baseDir/rdpsd --stop --config $cfgPath 2>/dev/null; pkill -TERM rdpsd 2>/dev/null; pkill -TERM rdps-helper 2>/dev/null; sleep 1; pkill -9 rdpsd 2>/dev/null; pkill -9 rdps-helper 2>/dev/null; mkdir -p $baseDir/tls && chmod 0700 $baseDir $baseDir/tls"
& $adb @adbArgs push $rdpsdBin "$baseDir/rdpsd" | Out-Null
& $adb @adbArgs push $helperDex "$baseDir/rdps-helper.dex" | Out-Null
& $adb @adbArgs shell "chmod 0755 $baseDir/rdpsd && chmod 0644 $baseDir/rdps-helper.dex"

if (Test-Path $managerApk) {
    & $adb @adbArgs install -r $managerApk | Out-Null
}

& $adb @adbArgs shell "printf '$Password\n' | $baseDir/rdpsd --set-password --user $Username --set-canvas-mode $CanvasMode --config $cfgPath"
& $adb @adbArgs shell "sed -i 's|/data/adb/rdpsd/tls|$baseDir/tls|g' $cfgPath"
& $adb @adbArgs shell "$baseDir/rdpsd --daemon --helper-dex $baseDir/rdps-helper.dex --config $cfgPath"
& $adb @adbArgs forward "tcp:$HostRdpPort" "tcp:3389" | Out-Null

Write-Host ""
Write-Host "============================================================="
Write-Host " Android RDPS (No-Root UID 2000 shell mode) is RUNNING!"
Write-Host "============================================================="
Write-Host " USB Forward  : 127.0.0.1:$HostRdpPort (or connect directly via phone Wi-Fi IP:3389)"
Write-Host " Username     : $Username"
Write-Host " Password     : $Password"
Write-Host " Manager App  : Open 'Android RDPS' on phone (connects via zero-root local RPC)"
Write-Host " Note         : Survives USB unplug until next phone reboot."
Write-Host "============================================================="
