param(
    [string]$AvdName = "rdps-api36",
    [int]$EmuPort = 5564,
    [int]$HostRdpPort = 13390,
    [string]$GpuMode = "auto"
)

$ErrorActionPreference = "Stop"

$sdkRoot = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "D:\Scoop\apps\android-clt\current" }
$env:ANDROID_HOME = $sdkRoot
$env:ANDROID_SDK_ROOT = $sdkRoot
$env:ANDROID_AVD_HOME = "D:\Android\avd"
Remove-Item Env:HTTP_PROXY, Env:HTTPS_PROXY, Env:ALL_PROXY -ErrorAction SilentlyContinue

$adb = Join-Path $sdkRoot "platform-tools\adb.exe"
$emulator = Join-Path $sdkRoot "emulator\emulator.exe"
$serial = "emulator-$EmuPort"

$repoRoot = Resolve-Path "$PSScriptRoot\.."
$rdpsdBin = Join-Path $repoRoot "build\android\x86_64\rdpsd"
$helperDex = Join-Path $repoRoot "build\android\rdps-helper.dex"

if (-not (Test-Path $rdpsdBin) -or -not (Test-Path $helperDex)) {
    throw "Missing Android build artifacts; run scripts\build-android.ps1 first."
}

Write-Host "Starting headless emulator '$AvdName' on $serial (-gpu $GpuMode)..."
$emuProc = Start-Process -FilePath $emulator -ArgumentList @(
    "-avd", $AvdName,
    "-port", "$EmuPort",
    "-no-window",
    "-no-audio",
    "-no-boot-anim",
    "-no-snapshot-save",
    "-gpu", $GpuMode
) -PassThru -WindowStyle Hidden

try {
    & $adb start-server | Out-Null
    Write-Host "Waiting for $serial boot completion..."
    $deadline = (Get-Date).AddSeconds(150)
    $booted = $false
    while ((Get-Date) -lt $deadline) {
        if ($emuProc.HasExited) {
            throw "Emulator process exited prematurely with code $($emuProc.ExitCode)"
        }
        $prop = & $adb -s $serial shell getprop sys.boot_completed 2>$null
        if ($LASTEXITCODE -eq 0 -and $prop -and $prop.Trim() -eq "1") {
            $booted = $true
            break
        }
        Start-Sleep -Seconds 2
    }
    if (-not $booted) {
        throw "Timed out waiting for $AvdName to finish booting"
    }

    Write-Host "Elevating adbd to root..."
    & $adb -s $serial root | Out-Null
    Start-Sleep -Seconds 2
    & $adb -s $serial wait-for-device

    # Wake screen & unlock keyguard so Launcher renders live frames on Display 0
    & $adb -s $serial shell "input keyevent KEYCODE_WAKEUP; wm dismiss-keyguard" 2>$null | Out-Null

    # Deploy into /data/adb (0700 root-only)
    & $adb -s $serial shell "pkill -9 rdpsd 2>/dev/null; pkill -9 rdps-helper 2>/dev/null; rm -rf /data/adb/rdpsd /data/local/tmp/rdpsd; mkdir -p /data/adb/modules/rdpsd/bin /data/adb/rdpsd && chmod 0700 /data/adb /data/adb/rdpsd"
    & $adb -s $serial push $rdpsdBin "/data/adb/modules/rdpsd/bin/rdpsd" | Out-Null
    & $adb -s $serial push $helperDex "/data/adb/modules/rdpsd/bin/rdps-helper.dex" | Out-Null
    & $adb -s $serial shell "chmod 0755 /data/adb/modules/rdpsd/bin/rdpsd && chmod 0644 /data/adb/modules/rdpsd/bin/rdps-helper.dex"

    Write-Host "`n--- Provisioning NLA credentials & starting rdpsd background daemon (--daemon) ---"
    & $adb -s $serial shell "printf 'EmuRdpPass#2026\n' | /data/adb/modules/rdpsd/bin/rdpsd --set-password --user android --config /data/adb/rdpsd/rdpsd.toml"
    & $adb -s $serial shell "/data/adb/modules/rdpsd/bin/rdpsd --daemon --config /data/adb/rdpsd/rdpsd.toml"
    Start-Sleep -Seconds 2

    Write-Host "`n--- Verifying --status --json & --reload (SIGHUP) on live Android ---"
    & $adb -s $serial shell "/data/adb/modules/rdpsd/bin/rdpsd --status --json --config /data/adb/rdpsd/rdpsd.toml"
    & $adb -s $serial shell "/data/adb/modules/rdpsd/bin/rdpsd --reload --config /data/adb/rdpsd/rdpsd.toml"

    & $adb -s $serial forward "tcp:$HostRdpPort" "tcp:3389" | Out-Null

    Write-Host "`n--- Running live GPU->Surface->MediaCodec->RDPGFX AVC420 benchmark against ${AvdName} (127.0.0.1:$HostRdpPort) ---"
    $env:RDPS_LIVE_ADDR = "127.0.0.1:$HostRdpPort"
    $env:RDPS_LIVE_USER = "android"
    $env:RDPS_LIVE_PASS = "EmuRdpPass#2026"

    Push-Location $repoRoot
    try {
        cargo test -p rdps-server --test nla_e2e live_target_egfx_avc420_smoke -- --ignored --nocapture
        if ($LASTEXITCODE -ne 0) {
            Write-Host "`n--- rdpsd daemon log on failure ---"
            & $adb -s $serial shell "cat /data/adb/rdpsd/rdpsd.log"
            throw "Live RDPGFX AVC420 verification failed against $AvdName"
        }
    } finally {
        Pop-Location
    }

    Start-Sleep -Seconds 1
    Write-Host "`n--- Post-disconnect helper cleanup check ---"
    $leftoverHelper = & $adb -s $serial shell "pidof rdps-helper || echo 'clean (no leftover rdps-helper)'"
    Write-Host "rdps-helper processes: $($leftoverHelper.Trim())"

    Write-Host "`n--- Live rdpsd daemon log ($AvdName) ---"
    & $adb -s $serial shell "cat /data/adb/rdpsd/rdpsd.log"

    Write-Host "`n--- Stopping rdpsd cleanly via --stop ---"
    & $adb -s $serial shell "/data/adb/modules/rdpsd/bin/rdpsd --stop --config /data/adb/rdpsd/rdpsd.toml"
    & $adb -s $serial forward --remove "tcp:$HostRdpPort" 2>$null | Out-Null
} finally {
    Write-Host "`nStopping emulator $serial..."
    & $adb -s $serial emu kill 2>$null | Out-Null
    if (-not $emuProc.HasExited) {
        $emuProc.WaitForExit(10000) | Out-Null
    }
    if (-not $emuProc.HasExited) {
        Stop-Process -Id $emuProc.Id -Force -ErrorAction SilentlyContinue
    }
}
