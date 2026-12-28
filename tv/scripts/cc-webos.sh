#!/bin/sh
# The webOS SDK's gcc with an explicit sysroot: the built-in one points to the folder of whoever built the SDK.
set -eu
: "${WEBOS_SDK:?set WEBOS_SDK to the folder arm-webos-linux-gnueabi_sdk-buildroot}"
exec "$WEBOS_SDK/bin/arm-webos-linux-gnueabi-gcc" --sysroot="$WEBOS_SDK/arm-webos-linux-gnueabi/sysroot" "$@"
