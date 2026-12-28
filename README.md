<div align="center">

<img src="assets/logo.svg" alt="" width="128">

# Hearthstoned

**A small realm picker for World of Warcraft private and LAN servers**

![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?style=flat-square&logo=rust)
![Platforms](https://img.shields.io/badge/platform-Linux%20%7C%20Windows-blue?style=flat-square)
![UI: GPUI](https://img.shields.io/badge/UI-GPUI-55b7e6?style=flat-square)

[Features](#features) • [Installation](#installation) • [Usage](#usage) • [Configuration](#configuration) • [Development](#development)

</div>

Hearthstoned saves you from editing `realmlist.wtf` by hand. Pick a realm from the list, and it points your game client at that server.

## Features

- **One-click switching**: updates `realmlist.wtf` and keeps your other settings, such as `set patchlist`
- **LAN discovery**: if you allow it, finds servers on your local network and adds them to the list
- **Current realm**: shows which realm your game is set to
- **Online status**: shows which realms accept connections
- **Realm management**: add, edit and remove realms in the app, or edit `realms.toml` yourself
- **Realm icons**: uses the favicon of the server's website when there is one

## Installation

**Linux**: run the [install script](install.sh). It installs the latest release into `/usr/local`, with a launcher entry and icon, and asks for your password if it needs root. Run it again to update.

```sh
curl -fsSL https://raw.githubusercontent.com/pepetrov0/hearthstoned/main/install.sh | sh
```

To install without root, use `| PREFIX="$HOME/.local" sh` instead, if `~/.local/bin` is on your `PATH`. To install by hand, download `hearthstoned-linux-x86_64.tar.gz` from the releases page and extract it into either folder.

To uninstall, delete `bin/hearthstoned`, `share/applications/hearthstoned.desktop` and `share/icons/hicolor/scalable/apps/hearthstoned.svg` from that folder.

**Windows**: download `hearthstoned-windows-x86_64.zip` from the releases page, extract it and put `hearthstoned.exe` wherever you like. Windows may warn about the download because it is not signed: choose **More info**, then **Run anyway**.

On first launch, choose your World of Warcraft folder, the one with `Wow.exe`. You can change it in **Settings**.

> [!NOTE]
> On Linux, the folder dialog needs `xdg-desktop-portal` and a backend for your desktop. Without them, put `game = "/path/to/wow"` in `~/.config/hearthstoned/state.toml`.

### Upgrading from an older version

Older versions lived in the game folder. When you choose that folder on first launch, your realms and settings are copied from it. You can then delete the old program, `realms.toml` and `.hearthstoned` there. On Linux, also delete `~/.local/share/applications/hearthstoned.desktop` before you install, if it is there, or the launcher keeps starting the old version.

### Building

You need a recent stable [Rust toolchain](https://rustup.rs) and, on Linux, the development packages for Wayland, X11 and fontconfig. Run `cargo build --release`; the program is in `target/release`.

## Usage

Run `hearthstoned`, choose a realm, then start the game as you normally do. Hearthstoned sets the realm but does not launch the game.

| Where      | Key           | Action                         |
| ---------- | ------------- | ------------------------------ |
| Realm list | `↑` / `↓`     | Move the selection             |
| Realm list | `Enter`       | Pick the realm, or add one     |
| Realm list | `E` / `F2`    | Edit the selected realm        |
| Realm list | `S`           | Open the settings              |
| Realm list | `Esc`         | Quit                           |
| Settings   | `↑` / `↓`     | Turn the scan off or on        |
| Settings   | `Ctrl+O`      | Choose the game folder         |
| Settings   | `Enter`       | Save                           |
| Settings   | `Esc`         | Close                          |
| Form       | `Tab`, `Shift+Tab`, `↑`, `↓` | Move between fields          |
| Form       | `Enter`       | Go to the address, or save     |
| Form       | `Ctrl+Delete` | Remove the realm being edited  |
| Form       | `Esc`         | Cancel                         |

The client's `Data/<locale>/realmlist.wtf` files are updated if they exist (TBC and WotLK). Otherwise, `realmlist.wtf` beside `Wow.exe` is used (vanilla).

## Configuration

The app keeps its files in `~/.config/hearthstoned` on Linux (or `$XDG_CONFIG_HOME/hearthstoned`) and `%APPDATA%\hearthstoned` on Windows.

Realms are stored in `realms.toml`. The file is created when you add your first realm or when one is found on your network.

```toml
[[realm]]
name = "My server"
host = "logon.example.com"
version = "3.3.5a" # optional, shown as a label

[[realm]]
name = "Basement PC"
host = "192.168.1.20:3724"
lan = true # optional, shows the LAN icon
```

The `host` is an IP address or hostname, with an optional port. The status check uses port `3724` if you leave it out.

`state.toml` holds the game folder, the scan settings and the realms you removed, so that the LAN scan does not add them again.

Downloaded icons are cached in `~/.cache/hearthstoned` on Linux (or `$XDG_CACHE_HOME/hearthstoned`) and `%LOCALAPPDATA%\hearthstoned` on Windows. Delete a cached icon to download it again. An empty file there marks a website without a usable icon, which is tried again after 7 days.

## Network activity

On start, Hearthstoned:

- scans for servers by connecting to port `3724` on the addresses in **Settings**, if the scan is on:
  - by default, the 254 addresses around each private IPv4 address of your computer, such as `10.7.0.X`
  - or the ones you enter, such as `10.7.1.X, 10.7.2.X`; `X` stands for every number and can replace the last two, so `10.7.X.X` is about 65,000 addresses and takes about 6 minutes
  - only private addresses (`10.*`, `172.16.*` to `172.31.*`, `192.168.*`) are accepted
- connects to each saved realm to check its status, then again about once a minute (every 50 to 70 seconds)
- downloads missing icons over HTTPS from each realm's website

> [!WARNING]
> The LAN scan is a port scan. On a work, school or public network, this may be against the rules or trigger security alerts.

Nothing is scanned until you choose **Scan** on first launch. **Don’t scan** sets the scan to **Off**.

## Development

```sh
cargo run    # run the app
cargo test   # run the tests
```

To publish a release, push a version tag such as `v0.1.0`.

`cargo run` uses your real settings. On Linux, `XDG_CONFIG_HOME=$PWD/target/config cargo run` keeps them apart.

| File           | Contents                                          |
| -------------- | ------------------------------------------------- |
| `src/main.rs`  | Window, realm list and startup tasks              |
| `src/form.rs`  | Add and edit form                                 |
| `src/realm.rs` | Config parsing, LAN scan, status checks, realmlist |
| `src/store.rs` | Saving `realms.toml` and the app's state          |
| `src/icon.rs`  | Icon download and cache                           |

## License

[MIT](LICENSE)
