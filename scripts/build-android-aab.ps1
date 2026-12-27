#requires -Version 5.1
<#
.SYNOPSIS
    Builds the Rust native library (arm64-v8a) via cargo-ndk and packages a
    Google Play-ready Android App Bundle (.aab) via Gradle (targetSdk 36).
#>
[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Release',
    [string]$AndroidSdkPath,
    [string]$AndroidNdkPath,
    [int]$VersionCode = 100,
    [string]$VersionName = '0.1.0',
    [switch]$ValidateOnly
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..'))
$androidDir = Join-Path $root 'apps/android'
$jniOut = Join-Path $androidDir 'app/src/main/jniLibs'

function Resolve-Dir([string[]]$candidates) {
    foreach ($c in $candidates) {
        if ($c -and (Test-Path -LiteralPath $c -PathType Container)) {
            return [IO.Path]::GetFullPath($c)
        }
    }
    return $null
}

$sdk = Resolve-Dir @($AndroidSdkPath, $env:ANDROID_HOME, $env:ANDROID_SDK_ROOT, (Join-Path $root '.tools/Android/Sdk'))
if (-not $sdk) { throw 'Android SDK not found. Set ANDROID_HOME or pass -AndroidSdkPath.' }
if (-not (Test-Path -LiteralPath (Join-Path $sdk 'platforms/android-36/android.jar'))) {
    throw 'Android SDK platform 36 is required for Google Play (since Aug 31, 2026). Install: sdkmanager "platforms;android-36" "build-tools;36.0.0"'
}

$ndk = Resolve-Dir @($AndroidNdkPath, $env:ANDROID_NDK_ROOT, (Join-Path $sdk 'ndk/30.0.16248370'), (Join-Path $root '.tools/Android/android-ndk-r30'))
if (-not $ndk) { throw 'Android NDK r30 not found. Set ANDROID_NDK_ROOT or pass -AndroidNdkPath.' }

$cargoNdk = Get-Command cargo-ndk -ErrorAction SilentlyContinue
if (-not $cargoNdk) { throw 'cargo-ndk is missing. Install with: cargo install cargo-ndk --locked' }

$gradleCmd = Get-Command gradle -ErrorAction SilentlyContinue
$gradlew = Join-Path $androidDir 'gradlew.bat'
if (-not $gradleCmd -and -not (Test-Path -LiteralPath $gradlew)) {
    throw 'Neither Gradle nor apps/android/gradlew.bat was found. Install Gradle 8.10+ or generate the wrapper.'
}

Write-Host "SDK: $sdk"
Write-Host "NDK: $ndk"
Write-Host "JNI output: $jniOut"
if ($ValidateOnly) {
    Write-Host 'AAB build prerequisites are ready.'
    return
}

$prevSdk = $env:ANDROID_HOME
$prevNdk = $env:ANDROID_NDK_ROOT
try {
    $env:ANDROID_HOME = $sdk
    $env:ANDROID_NDK_ROOT = $ndk

    Push-Location -LiteralPath $root
    try {
        $ndkArgs = @('ndk', '-t', 'arm64-v8a', '-p', '28', '-o', $jniOut, 'build', '-p', 'noctave-app', '--lib', '--locked')
        if ($Configuration -eq 'Release') { $ndkArgs += '--release' }
        & cargo @ndkArgs
        if ($LASTEXITCODE -ne 0) { throw "cargo-ndk build failed ($LASTEXITCODE)" }
    }
    finally { Pop-Location }

    Push-Location -LiteralPath $androidDir
    try {
        $task = if ($Configuration -eq 'Release') { ':app:bundleRelease' } else { ':app:bundleDebug' }
        $runner = if (Test-Path -LiteralPath $gradlew) { $gradlew } else { $gradleCmd.Source }
        & $runner $task "-PnoctaveVersionCode=$VersionCode" "-PnoctaveVersionName=$VersionName"
        if ($LASTEXITCODE -ne 0) { throw "Gradle $task failed ($LASTEXITCODE)" }
    }
    finally { Pop-Location }

    $variant = $Configuration.ToLowerInvariant()
    $aab = Join-Path $androidDir "app/build/outputs/bundle/$variant/app-$variant.aab"
    if (-not (Test-Path -LiteralPath $aab)) { throw "Expected AAB missing at $aab" }
    Write-Host "AAB ready: $aab"
}
finally {
    $env:ANDROID_HOME = $prevSdk
    $env:ANDROID_NDK_ROOT = $prevNdk
}
