param(
    [Parameter(Mandatory = $true)]
    [string]$AvdName,
    [int]$Port = 5560
)

$ErrorActionPreference = "Stop"

$sdkRoot = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "D:\Scoop\apps\android-clt\current" }
$env:ANDROID_HOME = $sdkRoot
$env:ANDROID_SDK_ROOT = $sdkRoot
$env:ANDROID_AVD_HOME = "D:\Android\avd"
$adb = Join-Path $sdkRoot "platform-tools\adb.exe"
$emulator = Join-Path $sdkRoot "emulator\emulator.exe"
$serial = "emulator-$Port"

$repoRoot = Resolve-Path "$PSScriptRoot\.."
$rdpsdBin = Join-Path $repoRoot "build\android\x86_64\rdpsd"
$helperDex = Join-Path $repoRoot "build\android\rdps-helper.dex"

if (-not (Test-Path $rdpsdBin) -or -not (Test-Path $helperDex)) {
    throw "Missing Android build artifacts; run scripts\build-android.ps1 first."
}

Write-Host "Starting headless emulator '$AvdName' on $serial..."
$emuProc = Start-Process -FilePath $emulator -ArgumentList @(
    "-avd", $AvdName,
    "-port", "$Port",
    "-no-window",
    "-no-audio",
    "-no-boot-anim",
    "-no-snapshot-save",
    "-gpu", "swiftshader_indirect"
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

    # Simulate exact Magisk / KernelSU / APatch 0700 /data/adb directory structure
    & $adb -s $serial shell "mkdir -p /data/adb/modules/rdpsd/bin /data/adb/rdpsd && chmod 0700 /data/adb /data/adb/rdpsd"
    & $adb -s $serial push $rdpsdBin "/data/adb/modules/rdpsd/bin/rdpsd" | Out-Null
    & $adb -s $serial push $helperDex "/data/adb/modules/rdpsd/bin/rdps-helper.dex" | Out-Null
    & $adb -s $serial shell "chmod 0755 /data/adb/modules/rdpsd/bin/rdpsd && chmod 0644 /data/adb/modules/rdpsd/bin/rdps-helper.dex"

    Write-Host "`n--- Testing stdin --set-password & --check-config ---"
    & $adb -s $serial shell "printf 'S3cureRdpPass2026!\n' | /data/adb/modules/rdpsd/bin/rdpsd --set-password --user kylin --config /data/adb/rdpsd/rdpsd.toml"
    & $adb -s $serial shell "/data/adb/modules/rdpsd/bin/rdpsd --check-config --config /data/adb/rdpsd/rdpsd.toml"
    & $adb -s $serial shell "ls -la /data/adb/rdpsd/rdpsd.toml"

    Write-Host "`n--- Running rdpsd --probe on $AvdName ---"
    & $adb -s $serial shell "/data/adb/modules/rdpsd/bin/rdpsd --probe --config /data/adb/rdpsd/rdpsd.toml"
    $probeCode = $LASTEXITCODE
    if ($probeCode -ne 0) {
        throw "rdpsd --probe exited with code $probeCode"
    }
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
