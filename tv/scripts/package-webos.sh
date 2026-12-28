#!/bin/sh
# Builds for ARM and makes dist/org.materialfy.tv_<version>_arm.ipk (needs WEBOS_SDK and Rust with the armv7-unknown-linux-gnueabi target).
set -eu
cd "$(dirname "$0")/.."
: "${WEBOS_SDK:?set WEBOS_SDK to the folder arm-webos-linux-gnueabi_sdk-buildroot}"
id=org.materialfy.tv
version=$(sed -n 's/.*"version": "\(.*\)".*/\1/p' webos/appinfo.json)
libraries="$WEBOS_SDK/arm-webos-linux-gnueabi/sysroot/usr/lib"

# a folder with only the static libstdc++: older LGs have one too old for the Canvas
mkdir -p target/webos-static
ln -sf "$("$WEBOS_SDK/bin/arm-webos-linux-gnueabi-gcc" -print-file-name=libstdc++.a)" target/webos-static/

cargo build --locked --release --target armv7-unknown-linux-gnueabi

# the TV puts /usr/lib ahead of our folder and uses its own SDL: a function missing there kills the app before the log
nm=$(ls "$WEBOS_SDK"/bin/*-nm | head -n 1)
for function in $("$nm" -D --undefined-only target/armv7-unknown-linux-gnueabi/release/materialfy-tv | sed -n 's/.* U \(SDL_[A-Za-z0-9_]*\).*/\1/p'); do
    grep -qx "$function" webos/sdl-symbols.txt || { echo "webOS 4's SDL has no $function" >&2; exit 1; }
done

rm -rf dist/ipk
app="dist/ipk/data/usr/palm/applications/$id"
package="dist/ipk/data/usr/palm/packages/$id"
mkdir -p "$app/bin" "$app/lib" "$package" dist/ipk/control
cp target/armv7-unknown-linux-gnueabi/release/materialfy-tv "$app/bin/"
cp webos/appinfo.json webos/icon.png webos/largeIcon.png "$app/"
# fallback for a TV without SDL2; webOS 4 uses its own even with this one here
cp -L "$libraries/libSDL2-2.0.so.0" "$app/lib/"
printf '{"id":"%s","version":"%s","app":"%s"}\n' "$id" "$version" "$id" > "$package/packageinfo.json"
cat > dist/ipk/control/control <<END
Package: $id
Version: $version
Section: misc
Priority: optional
Architecture: arm
Installed-Size: $(du -sb dist/ipk/data | cut -f1)
Maintainer: Materialfy
Description: Materialfy TV
webOS-Package-Format-Version: 2
webOS-Packager-Version: x.y.x
END
echo 2.0 > dist/ipk/debian-binary
tar --owner=0 --group=0 --format=gnu -czf dist/ipk/control.tar.gz -C dist/ipk/control control
tar --owner=0 --group=0 --format=gnu -czf dist/ipk/data.tar.gz -C dist/ipk/data usr
ipk="dist/${id}_${version}_arm.ipk"
rm -f "$ipk"
# the TV's installer rejects GNU ar, which writes "control.tar.gz/" with a slash in the name
{
    printf '!<arch>\n'
    for part in debian-binary control.tar.gz data.tar.gz; do
        size=$(stat -c %s "dist/ipk/$part")
        printf '%-16s%-12s%-6s%-6s%-8s%-10s`\n' "$part" 0 0 0 100644 "$size"
        cat "dist/ipk/$part"
        [ $((size % 2)) -eq 0 ] || printf '\n'
    done
} > "$ipk"
rm -rf dist/ipk
echo "$ipk"
