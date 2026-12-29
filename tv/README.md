# Materialfy TV

Spotify on the TV by remote control: Rust and SDL2, no browser. Needs Spotify Premium.

It is a separate app from desktop Materialfy, not a build of it: old TVs have no Qt and little memory (the LG it was
written for has 641 MB of RAM). It has its own workspace in this folder, so the main build doesn't change, and it uses
`crates/mf-lyrics` and the same librespot fork.

- Sign in once with a QR code, or pick "Materialfy TV" in the phone's device list.
- Home with radios, quick access, recently played and new releases, search, library, playlists, albums, artists and podcasts.
- Lyrics animated by word like on the desktop, with size, strength and offset. Picking a line jumps to it.
- Canvas, a spinning cover that follows the beat, Smart Shuffle with its suggestions marked in the queue.
- Spotify's DJ, with its voice on or off, and a 3 to 12 second crossfade.
- Friends: what they are listening to, and Spotify messages with ready replies or the song that is playing. Jam: the TV shows a QR and whoever scans it joins the queue.
- "Watch the video" plays the song's video. On LG it opens on top of the app without leaving it (a second package of ours shows it, with no icon), and the music continues where it stopped. On Android and Linux it opens the official Spotify app.
- If the TV closes the app for lack of memory, it comes back playing where it was.
- It can report plays to Spotify (off by default). Spotify does not add them to the weekly minutes yet. Wrapped opens full screen from the account screen.
- Playlist folders, new playlists that start with the song, and Don't recommend, which only applies to this TV.
- Moves the music to a phone or a computer and back. While another device plays, the TV shows and controls it.
- Editable queue, like, follow, save, add to a playlist, radio and a sleep timer.
- Account screen: library in numbers, time listened on this TV and the account's top songs and artists.
- From 720p to 4K, color taken from the cover, pure black background for OLED. English, Portuguese and Russian.

Left out: equalizer, local files, joining a Jam from the TV and the volume of another device.

| Remote | What it does |
| --- | --- |
| Arrows and OK | move and choose |
| Hold OK, Menu or the yellow button | options: queue, like, playlist, radio, artist, album |
| Back | undoes the last thing; on home it opens the menu, and there it asks before closing |
| ◀ at the edge | opens the menu |
| ▲ on Now playing | goes to the progress bar; ◀ ▶ move 10 s |
| ▶ again on the last button of Now playing | enters the lyrics or the queue |
| Gamepad | D-pad or stick, A chooses, B goes back, X pauses, Y opens the options, L and R change songs. Not on LG |
| Magic Remote and mouse | point and click; holding the click opens the options |

## Where it runs

"Tested" means someone saw it running there. "Builds" means only that.

| TV | Status |
| --- | --- |
| LG webOS 4 | tested on a 32LK615BPSB with a real account |
| LG webOS 3.5, and 5 or newer | same package, not tested |
| Android TV 11 | tested only in the x86 emulator, up to the QR sign-in: no account and no sound |
| Android TV, Google TV, Fire TV with Fire OS | the `arm64-v8a` and `armeabi-v7a` APKs build, not tested on a device. Android 5 or newer |
| Linux x86_64 | opens and draws every screen with fake data |
| Linux ARM64 and 32-bit ARM (TV box, Raspberry Pi) | builds, not tested. Debian 12 or newer |
| Samsung (Tizen), Roku, Fire TV with Vega OS | don't run: none of them accepts a native app like this |

On Android the music pauses when the app leaves the foreground.

## Installing

**LG, without root.** Create an account at <https://webostv.developer.lge.com>, install "Developer Mode" from the TV's store, turn on
"Dev Mode Status" and "Key Server", and install both `.ipk` files with [Dev Manager](https://github.com/webosbrew/dev-manager-desktop/releases).
Developer mode expires and LG then removes the apps installed through it, so press "Extend" now and then. If the app opens and
closes, the log is in `/tmp/materialfy-tv.log`.

**Android TV, Google TV, Fire TV.** Turn on debugging, then `adb connect TV_IP` and `adb install` the `armeabi-v7a` APK. If the TV
refuses it, use `arm64-v8a`.

**Linux.** Unpack the `.tar.gz` and run `./install.sh`, or `./install.sh autostart` to open it with the session. Needs the
system's SDL2.

## Building

All of them need a C++ compiler for the Canvas decoder. Packages go to `dist/`.

webOS, with [webosbrew/native-toolchain](https://github.com/webosbrew/native-toolchain) and the Rust target `armv7-unknown-linux-gnueabi`:

```sh
export WEBOS_SDK=/path/to/arm-webos-linux-gnueabi_sdk-buildroot
scripts/package-webos.sh
```

Android, with NDK r28, build-tools and platform 36, the SDL2 2.32 source, a JDK and the Rust targets `aarch64-linux-android` and
`armv7-linux-androideabi`:

```sh
export ANDROID_NDK=/path/to/android-ndk-r28c ANDROID_BUILD_TOOLS=/path/to/build-tools/36.0.0
export ANDROID_JAR=/path/to/platforms/android-36/android.jar SDL2_SOURCE=/path/to/SDL2-2.32.10
scripts/package-android.sh
```

The script creates a signing key in `~/.local/share/materialfy-tv`. Keep it: without the same key an installed app can't be updated.

Linux: `cargo build --release` with the system's SDL2, or `scripts/package-linux.sh x86_64` (`arm64`, `armhf`) on Debian 12.

The screens can be seen on a computer without an account or a TV: `MATERIALFY_TV_DEMO=play cargo run`. The top of `src/demo.rs`
explains how to take pictures and record.
