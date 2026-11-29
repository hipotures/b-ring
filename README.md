# B-Ring

Self-hosted hybrid file space: Android devices (**Moons**) orbit a Linux
workstation (**Ring**) that keeps plain files on disk as the single source of
truth.

- Design: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
- Android / Wi-Fi ADB cheatsheet: [`docs/ANDROID_DEV.md`](docs/ANDROID_DEV.md)
- Workspace: `crates/bring-core`, `crates/bringd`, `crates/bring-cli` (`bring`),
  `crates/bring-uniffi`, `crates/bring-moon` (Linux Moon); Android client in
  `android/`.

## Screenshots

UI built with [The Mechanics](https://github.com/hipotures/the-mechanics) in **Light**, **Dark**, and **Coffee** themes:

<table>
  <tr>
    <td align="center"><img src="docs/screenshots/01_light_home_nas.png" width="210" alt="Home (Light)" /><br /><sub>Home · Light</sub></td>
    <td align="center"><img src="docs/screenshots/02_light_folder_pixel9.png" width="210" alt="Folders (Light)" /><br /><sub>Folders · Light</sub></td>
    <td align="center"><img src="docs/screenshots/03_light_files_camera.png" width="210" alt="Files (Light)" /><br /><sub>Files · Light</sub></td>
    <td align="center"><img src="docs/screenshots/05_light_activity.png" width="210" alt="Sync activity (Light)" /><br /><sub>Sync activity · Light</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/06_light_ring_settings.png" width="210" alt="Ring settings (Light)" /><br /><sub>Ring settings · Light</sub></td>
    <td align="center"><img src="docs/screenshots/04_light_watched_folders.png" width="210" alt="Watched folders & Offload (Light)" /><br /><sub>Watched folders · Light</sub></td>
    <td align="center"><img src="docs/screenshots/07_dark_home_nas.png" width="210" alt="Home (Dark)" /><br /><sub>Home · Dark</sub></td>
    <td align="center"><img src="docs/screenshots/08_dark_files_documents.png" width="210" alt="Documents (Dark)" /><br /><sub>Documents · Dark</sub></td>
  </tr>
  <tr>
    <td align="center"><img src="docs/screenshots/09_dark_activity.png" width="210" alt="Sync activity (Dark)" /><br /><sub>Sync activity · Dark</sub></td>
    <td align="center"><img src="docs/screenshots/10_dark_settings.png" width="210" alt="Settings (Dark)" /><br /><sub>Settings · Dark</sub></td>
    <td align="center"><img src="docs/screenshots/11_coffee_home_archive.png" width="210" alt="Home (Coffee)" /><br /><sub>Home · Coffee</sub></td>
    <td align="center"><img src="docs/screenshots/12_coffee_add_ring.png" width="210" alt="Pair Ring (Coffee)" /><br /><sub>Pair Ring · Coffee</sub></td>
  </tr>
</table>

## Running the Ring

```sh
cargo install --path crates/bringd --locked
cargo install --path crates/bring-cli --locked
install -Dm644 dist/systemd/bringd.service ~/.config/systemd/user/bringd.service
systemctl --user daemon-reload
systemctl --user enable --now bringd
loginctl enable-linger "$USER"      # optional: keep running without a login

bring status
bring pair                          # QR code + code for manual entry
bring pair --sound --ble            # …also play it as sound and offer it over Bluetooth LE
bring pair --sound --sound-band high  # …as near-ultrasound (18–21 kHz, inaudible to most adults)
bring devices
bring rename <slug|id> <name>
bring revoke <slug|id>

# Later updates (rebuilds bringd + bring, updates unit, restarts safely):
./dist/update-ring.sh --pull
```

`bringd` works without a config file. To change defaults, create
`~/.config/bring/bringd.toml`:

```toml
ring_root   = "~/B-Ring"                 # plain files live here
data_dir    = "~/.local/share/bring"     # index, thumbnails, TLS identity
lan_listen  = "0.0.0.0:7443"             # HTTPS (self-signed, pinned by Moons)
# proxy_listen = "127.0.0.1:7480"        # plain HTTP for a TLS reverse proxy
# wan_url      = "https://files.example.org"
# advertise_ip = "192.168.1.10"          # LAN IP put into pairing codes
# folders     = ["DCIM", "Download", "Inbox"] # optional folders to pre-create on start (empty by default)
debounce_ms = 2000                       # quiet time before a change is indexed
ffmpeg      = "ffmpeg"                   # video/HEIC thumbnails (optional)
notifications = false                    # desktop notifications on uploads (off by default)
pairing_ttl_secs = 300
min_free_percent = 5                     # refuse uploads below N% free disk space (1..=99)
```

## Desktop Moon (`bring-moon`)

A desktop (Linux; macOS is written for but not yet tested on a Mac) can be a Moon: `bring-moon` runs the
same sync engine as the Android app and uploads watched folders to
`<device_slug>/<folder name>` on the Ring. It never deletes local files
(offload is forced off). `bring-moon serve` is the daemon: sync loop plus a
web UI on `127.0.0.1:7690`; it prints the login link when it starts, and
`bring-moon open` opens it in the browser later.

```sh
cargo install --path crates/bring-moon --locked
bring-moon serve              # prints the link to the web UI; Ctrl+C stops it
bring-moon autostart on       # start at login (systemd user unit / macOS LaunchAgent)
bring-moon pair <code>        # the text code printed by `bring pair` on the Ring
bring-moon add ~/Pictures     # --as <ring folder> for another place
bring-moon open               # web UI: pairing, folders, activity
```

Pairing, folders (with a folder picker), sync now, the activity log and a
browser for the Ring's files (thumbnails, photo viewer, video and audio
playback with seeking, download) are in the
web UI too; it works at desktop and phone widths. `bring-moon status`
prints the state in the terminal. Without the daemon, `bring-moon sync`
runs once and `bring-moon watch` keeps syncing; only one process syncs at a
time.

Start at login is also a switch in the web UI's Settings; `autostart off`
removes it. On Linux it is a systemd user unit (the hand-written
`dist/systemd/bring-moon.service` works too), on macOS a LaunchAgent that logs
to `~/Library/Logs/bring-moon.log`. Turning it on does not start a second
daemon; the entry takes over from the next login.

Data lives in `~/.local/share/bring-moon/moon.db`, the device token in
`~/.config/bring-moon/tokens.json` (`0600`); on macOS both are in
`~/Library/Application Support/bring-moon/`. `--home DIR` / `BRING_MOON_HOME`
puts both in one directory (handy for containers); autostart keeps it.

On macOS, Desktop, Documents, Downloads and external drives are protected:
the daemon cannot ask for access, so give `bring-moon` access in System
Settings → Privacy & Security → Files and Folders (or Full Disk Access).
The folder picker and `add` say so when macOS denies access.

## Development

```sh
cargo test --workspace
# Manual smoke test of the real binary (shows a desktop notification):
cargo test -p bringd --test smoke -- --ignored --nocapture
```

## Android app

Target devices are all `arm64-v8a`. One-time setup (Android command-line
tools in `~/Android/Sdk`, or set `ANDROID_HOME` / `android/local.properties`):

```sh
sdkmanager "ndk;30.0.16248370" "platforms;android-37.2" "build-tools;37.0.0" "platform-tools"
rustup target add aarch64-linux-android
cargo install cargo-ndk --locked
```

Build, test and install (Gradle builds the Rust engine through
`android/build-rust.sh` first):

```sh
cd android
./gradlew testDebugUnitTest assembleDebug
adb install -r app/build/outputs/apk/debug/app-debug.apk
```

The APK is arm64-v8a only. To also run it in an x86_64 emulator (needs
`rustup target add x86_64-linux-android`):

```sh
./gradlew -Pbring.abis=arm64-v8a,x86_64 assembleDebug
```

`android/build-rust.sh` can also be run on its own (`--debug` for an
unoptimized build). Its outputs are generated and gitignored:
`app/src/main/jniLibs/arm64-v8a/libbring_uniffi.so` and the Kotlin bindings
in `app/src/generated/kotlin/`.

First run: pair with `bring pair` (scan the QR code or type the code), then
grant all-files access and pick the folders to back up in Settings.
