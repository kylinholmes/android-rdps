param(
    [switch]$DebugBuild
)

$ErrorActionPreference = "Stop"

$repoRoot = Resolve-Path "$PSScriptRoot\.."
$outRoot = Join-Path $repoRoot "build\android"
New-Item -ItemType Directory -Force -Path $outRoot | Out-Null

# 1. Build rdps-helper.dex
& "$PSScriptRoot\build-helper.ps1" -OutDir $outRoot
if ($LASTEXITCODE -ne 0) {
    throw "build-helper.ps1 failed"
}

# 2. Cross-compile rdpsd for arm64-v8a and x86_64 (API 30+)
$sdkRoot = $env:ANDROID_HOME
if (-not $sdkRoot) {
    $sdkRoot = "D:\Scoop\apps\android-clt\current"
}
$ndkDir = Get-ChildItem (Join-Path $sdkRoot "ndk") -Directory |
    Sort-Object Name -Descending |
    Select-Object -First 1
if (-not $ndkDir) {
    throw "No Android NDK found under $sdkRoot\ndk"
}
$env:ANDROID_NDK_HOME = $ndkDir.FullName

$profileDir = if ($DebugBuild) { "debug" } else { "release" }

Push-Location $repoRoot
try {
    Write-Host "Cross-compiling rdpsd via cargo-ndk (API 30, arm64-v8a + x86_64, $profileDir)..."
    if ($DebugBuild) {
        cargo ndk -t arm64-v8a -t x86_64 --platform 30 build -p rdpsd
    } else {
        cargo ndk -t arm64-v8a -t x86_64 --platform 30 build -p rdpsd --release
    }
    if ($LASTEXITCODE -ne 0) {
        throw "cargo ndk build failed with exit code $LASTEXITCODE"
    }

    $targetBase = (cargo metadata --no-deps --format-version 1 | ConvertFrom-Json).target_directory

    $abiMap = @{
        "arm64-v8a" = "aarch64-linux-android"
        "x86_64"    = "x86_64-linux-android"
    }
    foreach ($abi in $abiMap.Keys) {
        $triple = $abiMap[$abi]
        $srcBin = Join-Path $targetBase "$triple\$profileDir\rdpsd"
        $dstDir = Join-Path $outRoot $abi
        New-Item -ItemType Directory -Force -Path $dstDir | Out-Null
        $dstBin = Join-Path $dstDir "rdpsd"
        Copy-Item -Force $srcBin $dstBin
        $mb = [math]::Round((Get-Item $dstBin).Length / 1MB, 2)
        Write-Host "Packaged $dstBin ($mb MB)"
    }
} finally {
    Pop-Location
}
