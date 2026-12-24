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

| Way | Pixel 10, 3 real photos | Emulator, Android 16, made-up photo |
| --- | --- | --- |
| 1. Android's standard picker, which Rune uses | Location blanked out | Blanked out |
| 2. The same picker, asking for the location | **Kept** | Blanked out; this version ignores the request |
| 3. Reading the gallery directly, with photo and photo location access | Kept | Kept |
| 4. Shared to the app | Not tested | Kept, but shared from a test command |

The Pixel's photos are JPEG, 2 to 3 MB, and have the capture time with its time zone.

So the app can use the standard picker with one extra option, and needs no photo grid of its own. `android/src/PhotoActivity.kt` adds that option without changing Rune. On older Android versions, which ignore it, reading the gallery directly is the fallback.

Still open: whether way 2 also works before the app has any photo access, because the order of the taps on the phone is not known, and sharing from the real gallery app.
