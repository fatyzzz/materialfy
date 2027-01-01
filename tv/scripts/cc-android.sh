#!/bin/sh
# The NDK's clang for the target cargo is building (MATERIALFY_NDK_TARGET is set by package-android.sh).
set -eu
# --target goes last because ring passes its own "arm-none-linux-android", without the API level or armv7
exec "$ANDROID_NDK/toolchains/llvm/prebuilt/linux-x86_64/bin/clang" "$@" --target="$MATERIALFY_NDK_TARGET"
