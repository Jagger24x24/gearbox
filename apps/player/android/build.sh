#!/bin/sh
# Build the player for Android into target/android/gearbox-player.apk.
#
# It needs Rust's library for phones, and Android's tools, but no Gradle:
#   rustup target add aarch64-linux-android
#   sdkmanager "ndk;30.0.16248370" "platforms;android-36" "build-tools;36.0.0"
# ANDROID_HOME is where the tools are.
set -eu
cd "$(dirname "$0")/../../.."

OLDEST=30
NEWEST=36
target=aarch64-linux-android
sdk="${ANDROID_HOME:-$HOME/Android/Sdk}"
ndk="$sdk/ndk/30.0.16248370"
tools="$sdk/build-tools/36.0.0"
platform="$sdk/platforms/android-$NEWEST/android.jar"
for needed in "$ndk" "$tools" "$platform"; do
    [ -e "$needed" ] || { echo "$needed is missing" >&2; exit 1; }
done

compiler="$(echo "$ndk"/toolchains/llvm/prebuilt/*/bin)"
export CC_aarch64_linux_android="$compiler/$target$OLDEST-clang"
export CXX_aarch64_linux_android="$compiler/$target$OLDEST-clang++"
export AR_aarch64_linux_android="$compiler/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$CC_aarch64_linux_android"
# The windows of plugins are drawn by a library in C++. Its own library becomes a part of the player.
export CXXSTDLIB_aarch64_linux_android=c++_static
flags="-C link-arg=-lc++abi"
# The player takes the events of controllers first, as the library for the window drops them.
flags="$flags -C link-arg=-Wl,--wrap=AInputQueue_getEvent"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$flags"

built="${CARGO_TARGET_DIR:-target}"
cargo rustc --release --locked -p gearbox-player --lib --crate-type cdylib --target "$target"

out=target/android
mkdir -p "$out/lib/arm64-v8a"
"$compiler/llvm-strip" -o "$out/lib/arm64-v8a/libgearbox_player.so" \
    "$built/$target/release/libgearbox_player.so"
"$tools/aapt2" compile --dir apps/player/android/res -o "$out/resources.zip"
"$tools/aapt2" link -I "$platform" --manifest apps/player/android/AndroidManifest.xml \
    --min-sdk-version "$OLDEST" --target-sdk-version "$NEWEST" --version-code 1 --version-name 0.1.0 \
    -o "$out/unaligned.apk" "$out/resources.zip"
# The system reads the library right from the app, so it isn't compressed.
(cd "$out" && zip -q -0 unaligned.apk lib/arm64-v8a/libgearbox_player.so)
"$tools/zipalign" -f -P 16 4 "$out/unaligned.apk" "$out/aligned.apk"

# The key that Android's own tools use for apps that aren't in a store.
key="${ANDROID_KEY:-$HOME/.android/debug.keystore}"
if [ ! -e "$key" ]; then
    mkdir -p "$(dirname "$key")"
    keytool -genkeypair -keystore "$key" -storepass android -keypass android -alias androiddebugkey \
        -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Android Debug"
fi
"$tools/apksigner" sign --ks "$key" --ks-pass pass:android --out "$out/gearbox-player.apk" "$out/aligned.apk"
rm "$out/unaligned.apk" "$out/aligned.apk" "$out/resources.zip"
echo "$out/gearbox-player.apk"
