param(
    [switch]$DebugBuild,
    [switch]$SkipApk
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

    # 3. Build self-contained Kotlin companion app (rdps-manager.apk)
    #    Embeds stripped rdpsd (jniLibs/<abi>/librdpsd.so) and rdps-helper.dex (assets/) so
    #    Shizuku (non-root) and standalone Root installs work with zero external PC scripts.
    $apkDst = Join-Path $outRoot "rdps-manager.apk"
    $appDir = Join-Path $repoRoot "android\app"
    if (-not $SkipApk -and (Test-Path (Join-Path $appDir "build.gradle.kts"))) {
        $jniArm64 = Join-Path $appDir "src\main\jniLibs\arm64-v8a"
        $jniX64 = Join-Path $appDir "src\main\jniLibs\x86_64"
        $assetsDir = Join-Path $appDir "src\main\assets"
        New-Item -ItemType Directory -Force -Path $jniArm64, $jniX64, $assetsDir | Out-Null
        Copy-Item -Force (Join-Path $outRoot "arm64-v8a\rdpsd") (Join-Path $jniArm64 "librdpsd.so")
        Copy-Item -Force (Join-Path $outRoot "x86_64\rdpsd") (Join-Path $jniX64 "librdpsd.so")
        Copy-Item -Force (Join-Path $outRoot "rdps-helper.dex") (Join-Path $assetsDir "rdps-helper.dex")

        if (-not $env:JAVA_HOME -and (Test-Path "D:\Tools\jdk-21.0.12.1+1")) {
            $env:JAVA_HOME = "D:\Tools\jdk-21.0.12.1+1"
        }
        $env:ANDROID_HOME = $sdkRoot
        $env:ANDROID_SDK_ROOT = $sdkRoot
        Write-Host "Building self-contained rdps-manager.apk (with Shizuku + embedded rdpsd) via Gradle..."
        Push-Location $appDir
        try {
            gradle --no-daemon assembleRelease
            if ($LASTEXITCODE -ne 0) {
                throw "Gradle assembleRelease failed with exit code $LASTEXITCODE"
            }
        } finally {
            Pop-Location
        }
        $apkFile = Get-ChildItem (Join-Path $appDir "build\outputs\apk\release") -Filter "*.apk" |
            Select-Object -First 1
        if (-not $apkFile) {
            throw "No release APK found under android\app\build\outputs\apk\release"
        }
        Copy-Item -Force $apkFile.FullName $apkDst
        $apkMb = [math]::Round((Get-Item $apkDst).Length / 1MB, 2)
        Write-Host "Packaged $apkDst ($apkMb MB)"
    }

    # 4. Package universal Magisk / KernelSU / APatch module zip
    $modSrc = Join-Path $repoRoot "android\module"
    if (Test-Path $modSrc) {
        $stageDir = Join-Path $outRoot "module_stage"
        if (Test-Path $stageDir) {
            Remove-Item -Recurse -Force $stageDir
        }
        New-Item -ItemType Directory -Force -Path $stageDir | Out-Null

        foreach ($f in @("module.prop", "customize.sh", "service.sh", "action.sh", "uninstall.sh")) {
            $srcFile = Join-Path $modSrc $f
            if (Test-Path $srcFile) {
                $raw = [System.IO.File]::ReadAllText($srcFile)
                $lf = $raw.Replace("`r`n", "`n")
                [System.IO.File]::WriteAllText((Join-Path $stageDir $f), $lf, [System.Text.UTF8Encoding]::new($false))
            }
        }

        $metaRel = "META-INF\com\google\android"
        $metaSrcDir = Join-Path $modSrc $metaRel
        if (Test-Path $metaSrcDir) {
            $metaDstDir = Join-Path $stageDir $metaRel
            New-Item -ItemType Directory -Force -Path $metaDstDir | Out-Null
            foreach ($mf in @("update-binary", "updater-script")) {
                $ms = Join-Path $metaSrcDir $mf
                if (Test-Path $ms) {
                    $raw = [System.IO.File]::ReadAllText($ms)
                    $lf = $raw.Replace("`r`n", "`n")
                    [System.IO.File]::WriteAllText((Join-Path $metaDstDir $mf), $lf, [System.Text.UTF8Encoding]::new($false))
                }
            }
        }

        $filesDir = Join-Path $stageDir "files"
        New-Item -ItemType Directory -Force -Path (Join-Path $filesDir "arm64-v8a") | Out-Null
        New-Item -ItemType Directory -Force -Path (Join-Path $filesDir "x86_64") | Out-Null
        Copy-Item -Force (Join-Path $outRoot "arm64-v8a\rdpsd") (Join-Path $filesDir "arm64-v8a\rdpsd")
        Copy-Item -Force (Join-Path $outRoot "x86_64\rdpsd") (Join-Path $filesDir "x86_64\rdpsd")
        Copy-Item -Force (Join-Path $outRoot "rdps-helper.dex") (Join-Path $filesDir "rdps-helper.dex")
        if (Test-Path $apkDst) {
            Copy-Item -Force $apkDst (Join-Path $filesDir "rdps-manager.apk")
        }

        $zipDst = Join-Path $outRoot "android-rdps-module.zip"
        if (Test-Path $zipDst) {
            Remove-Item -Force $zipDst
        }
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [System.IO.Compression.ZipFile]::CreateFromDirectory($stageDir, $zipDst, [System.IO.Compression.CompressionLevel]::Optimal, $false)
        Remove-Item -Recurse -Force $stageDir
        $zipMb = [math]::Round((Get-Item $zipDst).Length / 1MB, 2)
        Write-Host "Packaged $zipDst ($zipMb MB)"
    }
} finally {
    Pop-Location
}
