# CompuAI GBA â€” Android

Kotlin app over the `gba-android` JNI bridge (`crates/gba-android`, cdylib
`libgbarust.so`). Landscape-first, thumb-friendly controls:

- D-pad with diagonal support, A/B, START/SELECT pills, L/R shoulders
- Top bar: pause, quick save/load, reset, 1x/2x speed, mute, FPS readout
- Pause menu with 3 save-state slots, hardware gamepad + keyboard support
- Library: SAF ROM import (copied into app-private storage so cart
  saves persist as `<rom>.sav`), optional real BIOS, recent-games list
- Engine thread at 59.7275 fps, 48 kHz mono AudioTrack, immersive mode

## Build

```powershell
# 1. Native libraries (x86_64, arm64-v8a, armeabi-v7a) -> app/src/main/jniLibs/
./build_native.ps1

# 2. APK (debug)
$env:ANDROID_HOME = "C:\Users\Eric\AppData\Local\Android\Sdk"
& "$env:ANDROID_HOME\cmdline-tools\latest\bin\sdkmanager.bat" --version   # sanity
C:\CompuAI\tools\gradle-8.9\bin\gradle.bat assembleDebug
# APK: app/build/outputs/apk/debug/app-debug.apk
```

`local.properties` (`sdk.dir=...`) is generated automatically by the
build script invocation below, or write it once by hand:

```powershell
"sdk.dir=C:\Users\Eric\AppData\Local\Android\Sdk" | Set-Content local.properties
```

## Install & run

```powershell
adb install -r app\build\outputs\apk\debug\app-debug.apk
adb shell am start -n net.compuai.gbarust/.MainActivity
```

Push a ROM for quick testing (it is picked up by the library scan):

```powershell
adb shell run-as net.compuai.gbarust mkdir -p files/roms
adb shell run-as net.compuai.gbarust cp /sdcard/Download/dummy.gba files/roms/
```

