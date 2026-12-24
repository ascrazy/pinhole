# Photo location test

A throwaway Rune app that answers two questions: does Rune work on the phone, and which ways of adding photos keep their location? It looks at photo metadata, shows only yes or no, and sends nothing. It has no internet permission.

## Build

```sh
cd experiments/phone
mise install                          # Java, Kotlin and Google's SDK manager
mise exec -- bash -c '$ANDROID_HOME/cmdline-tools/*/bin/android sdk install \
  platforms/android-36 build-tools/36.1.0 ndk/29.0.14206865 platform-tools'
mise exec -- rustup target add aarch64-linux-android
mise exec -- cargo install --locked --git https://github.com/anomalyco/rune \
  --rev fe9b5cfd5409a32d66958d3ecad4645197ae2c75 rune-cli
mise exec -- bash -c 'ANDROID_NDK_LATEST_HOME=$ANDROID_HOME/ndk/29.0.14206865 \
  rune android build --abi arm64-v8a --release'
```

Installing the SDK means accepting Google's licence. The build prints warnings about Kotlin metadata, which are harmless. `cargo test` runs the checks without a phone.

## Result, 2026-12-24

On an emulator with Android 16, using a made-up photo that has a location:

| Way | Location |
| --- | --- |
| 1. Android's standard picker, which Rune uses | Blanked out |
| 2. The same picker, asking for the location | Blanked out; this Android version ignores the request |
| 3. Reading the gallery directly, with photo and photo location access | Kept |
| 4. Shared to the app | Kept, but shared from a test command and not from a real gallery app |

So the app needs its own photo grid with photo access. `android/src/PhotoActivity.kt` shows that this fits into Rune without changing Rune.

Still to check on the real phone: whether the camera saves a location, the photo format, and sharing from the real gallery app.
