<#
.SYNOPSIS
  Builds libgbarust.so for Android ABIs with cargo + the NDK clang linker
  and copies the results into app/src/main/jniLibs/<abi>/.

.PARAMETER Abis
  Subset of: x86_64, arm64-v8a, armeabi-v7a. Default: all three.

.EXAMPLE
  ./build_native.ps1
  ./build_native.ps1 -Abis x86_64
#>
param(
    [string[]]$Abis = @("x86_64", "arm64-v8a", "armeabi-v7a")
)

$ErrorActionPreference = "Continue"
$Sdk = if ($env:ANDROID_HOME) { $env:ANDROID_HOME } else { "C:\Users\Eric\AppData\Local\Android\Sdk" }
$NdkDir = Get-ChildItem (Join-Path $Sdk "ndk") -Directory | Sort-Object Name -Descending | Select-Object -First 1
if (-not $NdkDir) { throw "No NDK found under $Sdk\ndk" }
$Ndk = $NdkDir.FullName
$env:ANDROID_NDK_ROOT = $Ndk
$env:ANDROID_NDK_HOME = $Ndk
$ClangBin = Join-Path $Ndk "toolchains\llvm\prebuilt\windows-x86_64\bin"
$RepoRoot = Split-Path $PSScriptRoot -Parent

$Map = @{
    "x86_64"       = "x86_64-linux-android"
    "arm64-v8a"    = "aarch64-linux-android"
    "armeabi-v7a"  = "armv7-linux-androideabi"
}

foreach ($abi in $Abis) {
    $triple = $Map[$abi]
    if (-not $triple) { throw "Unknown ABI: $abi" }
    $clangTriple = if ($abi -eq "armeabi-v7a") { "armv7a-linux-androideabi" } else { $triple }; $linker = Join-Path $ClangBin "${clangTriple}26-clang.cmd"
    $linkerXX = Join-Path $ClangBin "${clangTriple}26-clang++.cmd"
    if (-not (Test-Path $linker)) { throw "NDK linker not found: $linker" }
    $envKey = "CC_" + ($triple -replace "-", "_")
    Set-Item -Path "Env:$envKey" -Value $linker
    Set-Item -Path ("Env:CXX_" + ($triple -replace "-", "_")) -Value $linkerXX
    $env:RUSTFLAGS = "-C linker=$linker"
    Write-Host "==> cargo build --release -p gba-android --target $triple"
    cargo build --release -p gba-android --target $triple --manifest-path (Join-Path $RepoRoot "Cargo.toml")
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed for $triple" }
    $src = Join-Path $RepoRoot "target\$triple\release\libgbarust.so"
    $dstDir = Join-Path $PSScriptRoot "app\src\main\jniLibs\$abi"
    New-Item -ItemType Directory -Force $dstDir | Out-Null
    Copy-Item $src (Join-Path $dstDir "libgbarust.so") -Force
    Write-Host "    -> $dstDir\libgbarust.so ($((Get-Item $src).Length) bytes)"
}
Write-Host "Native build complete."
