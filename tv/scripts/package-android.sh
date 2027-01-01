#!/bin/bash
# Builds dist/materialfy-tv_<version>_<abi>.apk, one per ABI: arm64-v8a and armeabi-v7a (or the ones given as arguments).
# Needs ANDROID_NDK, ANDROID_BUILD_TOOLS, ANDROID_JAR (the platform's android.jar), SDL2_SOURCE (SDL2 2.32) and Rust with the targets.
# Signs with ANDROID_KEYSTORE (default: a key created in ~/.local/share/materialfy-tv). Keep that key: without it an installed app can't be updated.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${ANDROID_NDK:?}" "${ANDROID_BUILD_TOOLS:?}" "${ANDROID_JAR:?}" "${SDL2_SOURCE:?}"
export ANDROID_NDK
min_sdk=21 target_sdk=36
version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
IFS=. read -r a b c <<< "$version"
code=$((a * 10000 + b * 100 + c))
key=${ANDROID_KEYSTORE:-$HOME/.local/share/materialfy-tv/android.keystore}
password=$(dirname "$key")/android.password
work=android/build
tools=$ANDROID_NDK/toolchains/llvm/prebuilt/linux-x86_64/bin
abis=("$@"); [ ${#abis[@]} -gt 0 ] || abis=(arm64-v8a armeabi-v7a)
mkdir -p "$work" dist

if [ ! -f "$key" ]; then
    mkdir -p "$(dirname "$key")"
    (umask 077; head -c 24 /dev/urandom | base64 | tr -d '/+=\n' > "$password")
    keytool -genkeypair -keystore "$key" -storepass:file "$password" -alias materialfy -keyalg RSA -keysize 2048 \
        -validity 10000 -dname "CN=Materialfy TV" 2> /dev/null
    echo "new key in $key"
fi

# the Java part is the same for all of them
rm -rf "$work/classes" "$work/dex"
mkdir -p "$work/classes" "$work/dex"
javac -nowarn -Xlint:-options --release 8 -encoding UTF-8 -cp "$ANDROID_JAR" -d "$work/classes" \
    $(find "$SDL2_SOURCE/android-project/app/src/main/java" android/java -name '*.java') 2>&1 | { grep -E 'error' -A3 || true; }
"$ANDROID_BUILD_TOOLS/d8" --release --min-api $min_sdk --lib "$ANDROID_JAR" --output "$work/dex" $(find "$work/classes" -name '*.class')
"$ANDROID_BUILD_TOOLS/aapt2" compile --dir android/res -o "$work/res.zip"

for abi in "${abis[@]}"; do
    case $abi in
        arm64-v8a) rust=aarch64-linux-android ndk=aarch64-linux-android ;;
        armeabi-v7a) rust=armv7-linux-androideabi ndk=armv7a-linux-androideabi ;;
        x86) rust=i686-linux-android ndk=i686-linux-android ;;
        x86_64) rust=x86_64-linux-android ndk=x86_64-linux-android ;;
        *) echo "unknown ABI: $abi" >&2; exit 1 ;;
    esac
    sdl=$work/sdl-$abi
    if [ ! -f "$sdl/libSDL2.so" ]; then
        cmake -S "$SDL2_SOURCE" -B "$sdl" -G Ninja -DCMAKE_TOOLCHAIN_FILE="$ANDROID_NDK/build/cmake/android.toolchain.cmake" \
            -DANDROID_ABI="$abi" -DANDROID_PLATFORM=android-$min_sdk -DCMAKE_BUILD_TYPE=Release \
            -DSDL_STATIC=OFF -DSDL_TEST=OFF -DCMAKE_SHARED_LINKER_FLAGS=-Wl,-z,max-page-size=16384 > "$sdl.log"
        cmake --build "$sdl" --target SDL2 >> "$sdl.log"
    fi
    # openh264's x86 assembly is not PIC; this APK is only for the emulator
    noasm=; [ "$abi" = x86 ] && noasm=1
    upper=$(echo "$rust" | tr 'a-z-' 'A-Z_')
    env MATERIALFY_NDK_TARGET="$ndk$min_sdk" \
        "CARGO_TARGET_${upper}_LINKER=$PWD/scripts/cc-android.sh" \
        "CC_${rust//-/_}=$PWD/scripts/cc-android.sh" "CXX_${rust//-/_}=$PWD/scripts/cc-android.sh" \
        CXXSTDLIB=c++_static ${noasm:+OPENH264_NO_ASM=1} "AR_${rust//-/_}=$tools/llvm-ar" \
        "CARGO_TARGET_${upper}_RUSTFLAGS=-L native=$PWD/$sdl -C link-arg=-Wl,-z,max-page-size=16384 -C link-arg=-lc++abi" \
        cargo rustc --locked --release --lib --crate-type cdylib --target "$rust"

    package=$work/apk-$abi
    rm -rf "$package"
    mkdir -p "$package/lib/$abi"
    cp "target/$rust/release/libmaterialfy_tv.so" "$package/lib/$abi/libmain.so"
    cp -L "$sdl/libSDL2.so" "$package/lib/$abi/"
    "$tools/llvm-strip" "$package/lib/$abi/"*.so
    cp "$work/dex/classes.dex" "$package/"
    "$ANDROID_BUILD_TOOLS/aapt2" link -o "$work/raw.apk" -I "$ANDROID_JAR" --manifest android/AndroidManifest.xml \
        --min-sdk-version $min_sdk --target-sdk-version $target_sdk --version-code $code --version-name "$version" "$work/res.zip"
    (cd "$package" && zip -q -r ../raw.apk classes.dex lib)
    apk=dist/materialfy-tv_${version}_$abi.apk
    "$ANDROID_BUILD_TOOLS/zipalign" -f -P 16 4 "$work/raw.apk" "$work/aligned.apk"
    "$ANDROID_BUILD_TOOLS/apksigner" sign --ks "$key" --ks-pass "file:$password" --out "$apk" "$work/aligned.apk"
    rm -f "$apk.idsig" "$work/raw.apk" "$work/aligned.apk"
    echo "$apk"
done
