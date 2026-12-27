#requires -Version 5.1
[CmdletBinding()]
param(
    [string]$AndroidSdkPath,
    [string]$AndroidNdkPath,
    [ValidateSet('Debug', 'Release', 'ReleaseDev')]
    [string]$Configuration = 'Debug',
    [switch]$ValidateOnly
)

$ErrorActionPreference = 'Stop'
$noctaveProjectRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$noctaveTarget = 'aarch64-linux-android'

function Get-FirstDirectory {
    param([string[]]$Candidates)
    foreach ($candidate in $Candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Container)) {
            return [IO.Path]::GetFullPath($candidate)
        }
    }
    return $null
}

$noctaveSdk = Get-FirstDirectory @(
    $AndroidSdkPath,
    $env:ANDROID_HOME,
    $env:ANDROID_SDK_ROOT,
    (Join-Path $noctaveProjectRoot '.tools/Android/Sdk')
)
if (-not $noctaveSdk) {
    throw 'Android SDK not found. Set ANDROID_HOME or pass -AndroidSdkPath. See docs/android.md.'
}
if (-not (Test-Path -LiteralPath (Join-Path $noctaveSdk 'platforms/android-35/android.jar'))) {
    throw 'SDK platform 35 is missing. Install platforms;android-35 through Android Studio or sdkmanager.'
}
if (-not (Test-Path -LiteralPath (Join-Path $noctaveSdk 'build-tools/35.0.0'))) {
    throw 'SDK Build Tools 35.0.0 are missing. Install build-tools;35.0.0 through Android Studio or sdkmanager.'
}

$noctaveNdk = Get-FirstDirectory @(
    $AndroidNdkPath,
    $env:ANDROID_NDK_ROOT,
    $env:ANDROID_NDK_HOME,
    $env:NDK_HOME,
    (Join-Path $noctaveSdk 'ndk/30.0.16248370'),
    (Join-Path $noctaveProjectRoot '.tools/Android/android-ndk-r30')
)
if (-not $noctaveNdk -or -not (Test-Path -LiteralPath (Join-Path $noctaveNdk 'source.properties'))) {
    throw 'Android NDK not found. Set ANDROID_NDK_ROOT or pass -AndroidNdkPath. CI uses NDK 30.0.16248370.'
}

$noctaveCargoApk = Join-Path $noctaveProjectRoot '.tools/rust-tools/bin/cargo-apk.exe'
if (-not (Test-Path -LiteralPath $noctaveCargoApk)) {
    $noctaveInstalledApk = Get-Command cargo-apk -ErrorAction SilentlyContinue
    if (-not $noctaveInstalledApk) {
        throw 'cargo-apk missing. Run cargo install cargo-apk --version 0.10.0 --locked --root .tools/rust-tools.'
    }
    $noctaveCargoApk = $noctaveInstalledApk.Source
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue) -or -not (Get-Command rustup -ErrorAction SilentlyContinue)) {
    throw 'Rust is missing from PATH. Install Rust with rustup, then add aarch64-linux-android.'
}
$noctaveInstalledTargets = & rustup target list --installed
if ($LASTEXITCODE -ne 0 -or $noctaveInstalledTargets -notcontains $noctaveTarget) {
    throw 'Rust Android target missing. Run rustup target add aarch64-linux-android.'
}
if ($Configuration -eq 'Release' -and
    (-not $env:CARGO_APK_RELEASE_KEYSTORE -or -not $env:CARGO_APK_RELEASE_KEYSTORE_PASSWORD)) {
    throw 'Release signing requires CARGO_APK_RELEASE_KEYSTORE and CARGO_APK_RELEASE_KEYSTORE_PASSWORD. Keep both outside Git.'
}

# Set environment only for this script and its child processes, then restore it.
# SDK cache and the development keystore stay inside the ignored project tools.
$noctaveEnvironmentNames = @('ANDROID_HOME', 'ANDROID_SDK_ROOT', 'ANDROID_NDK_ROOT', 'ANDROID_USER_HOME', 'JAVA_HOME', 'PATH', 'CARGO_NET_OFFLINE', 'CARGO_APK_RELEASE_KEYSTORE', 'CARGO_APK_RELEASE_KEYSTORE_PASSWORD')
$noctavePreviousEnvironment = @{}
foreach ($name in $noctaveEnvironmentNames) {
    $noctavePreviousEnvironment[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
}

Push-Location -LiteralPath $noctaveProjectRoot
try {
    $env:ANDROID_HOME = $noctaveSdk
    # cargo-apk prefers the deprecated alias when both are set. Keep one
    # authoritative SDK path during this build and restore the alias afterward.
    $env:ANDROID_SDK_ROOT = $null
    $env:ANDROID_NDK_ROOT = $noctaveNdk
    $env:ANDROID_USER_HOME = Join-Path $noctaveProjectRoot '.tools/Android/user'
    if (-not $env:JAVA_HOME -and $env:JAVA -and (Test-Path -LiteralPath $env:JAVA)) {
        $env:JAVA_HOME = $env:JAVA
    }
    if ($env:JAVA_HOME) {
        $env:PATH = (Join-Path $env:JAVA_HOME 'bin') + [IO.Path]::PathSeparator + $env:PATH
    }
    foreach ($command in @('java', 'javac', 'keytool')) {
        if (-not (Get-Command $command -ErrorAction SilentlyContinue)) {
            throw "JDK tool '$command' missing. Set JAVA_HOME to a JDK 17 or newer (not a JRE)."
        }
    }
    Write-Host "Android SDK: $noctaveSdk"
    Write-Host "Android NDK: $noctaveNdk"
    if ($ValidateOnly) {
        Write-Host 'Android build prerequisites are ready.'
        return
    }
    # cargo-apk 0.10 does not accept --locked. Fetch with a locked resolution,
    # then package offline so dependency resolution cannot drift during build.
    & cargo fetch --locked --target $noctaveTarget
    if ($LASTEXITCODE -ne 0) {
        throw 'Locked dependency fetch failed. Resolve Cargo.lock before packaging.'
    }
    $env:CARGO_NET_OFFLINE = 'true'
    $noctaveBuildArguments = @('apk', 'build', '--package', 'noctave-app', '--lib', '--target', $noctaveTarget)
    if ($Configuration -eq 'Release' -or $Configuration -eq 'ReleaseDev') {
        $noctaveBuildArguments += '--release'
    }
    if ($Configuration -eq 'ReleaseDev') {
        $devKeystore = Join-Path $env:ANDROID_USER_HOME 'debug.keystore'
        if (-not (Test-Path -LiteralPath $devKeystore)) {
            throw "Local debug keystore missing at $devKeystore. Run a Debug build once or create it first."
        }
        $env:CARGO_APK_RELEASE_KEYSTORE = $devKeystore
        $env:CARGO_APK_RELEASE_KEYSTORE_PASSWORD = 'android'
    }
    & $noctaveCargoApk @noctaveBuildArguments
    if ($LASTEXITCODE -ne 0) {
        throw "Android build failed with exit code $LASTEXITCODE."
    }
    $noctaveProfile = if ($Configuration -eq 'Release' -or $Configuration -eq 'ReleaseDev') { 'release' } else { 'debug' }
    $noctaveTargetRoot = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $noctaveProjectRoot 'target' }
    $noctaveApks = @(Get-ChildItem -LiteralPath (Join-Path $noctaveTargetRoot "$noctaveProfile/apk") -Filter '*.apk' -Recurse |
        Where-Object { $_.Name -notmatch '-unaligned\.apk$' })
    if ($noctaveApks.Count -eq 0) {
        throw 'cargo-apk completed without an APK in its output directory.'
    }
    foreach ($apk in $noctaveApks) {
        Write-Host "APK ready: $($apk.FullName)"
    }
}
finally {
    foreach ($name in $noctaveEnvironmentNames) {
        [Environment]::SetEnvironmentVariable($name, $noctavePreviousEnvironment[$name], 'Process')
    }
    Pop-Location
}
