<div align="center">

<img src="assets/logo.svg" alt="" width="128">

# Hearthstoned

**A small realm picker for World of Warcraft private and LAN servers**

![Rust 2024](https://img.shields.io/badge/Rust-2024-orange?style=flat-square&logo=rust)
![Platforms](https://img.shields.io/badge/platform-Linux%20%7C%20Windows-blue?style=flat-square)
![UI: GPUI](https://img.shields.io/badge/UI-GPUI-55b7e6?style=flat-square)

[Features](#features) • [Installation](#installation) • [Usage](#usage) • [Configuration](#configuration) • [Development](#development)

</div>

Hearthstoned saves you from editing `realmlist.wtf` by hand. Pick a realm from the list, and it points your game client at that server and closes.

## Features

- **One-click switching**: updates `realmlist.wtf` and keeps your other settings, such as `set patchlist`
- **LAN discovery**: if you allow it, finds servers on your local network and adds them to the list
- **Current realm**: shows which realm your game is set to
- **Online status**: shows which realms accept connections
- **Realm management**: add, edit and remove realms in the app, or edit `realms.toml` yourself
- **Realm icons**: uses the favicon of the server's website when there is one
- **Self-cleaning list**: removes realms that stay offline for more than 7 days

## Installation

1. Download the file for your system from the releases page:
   - Windows: `hearthstoned.exe`
   - Linux: `hearthstoned-linux-x86_64.tar.gz`, then extract it
2. Put the program in your game folder, next to `Wow.exe`.
3. Run it.

On Linux, the first run from the game folder adds a launcher entry and icon to `~/.local/share` (`applications/hearthstoned.desktop` and `icons/hicolor/scalable/apps/hearthstoned.svg`). Delete those two files if you remove the app.

Windows may warn about the download because it is not signed: choose **More info**, then **Run anyway**.

To build it yourself, you need a recent stable [Rust toolchain](https://rustup.rs) and, on Linux, the development packages for Wayland, X11 and fontconfig. Run `cargo build --release`; the program is in `target/release`.

> [!IMPORTANT]
> The program looks for the game and keeps its files in the folder that contains the executable, not in the current working directory.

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
| Settings   | `Enter`       | Save                           |
| Settings   | `Esc`         | Close                          |
| Form       | `Tab`, `Shift+Tab`, `↑`, `↓` | Move between fields          |
| Form       | `Enter`       | Go to the address, or save     |
| Form       | `Ctrl+Delete` | Remove the realm being edited  |
| Form       | `Esc`         | Cancel                         |

The client's `Data/<locale>/realmlist.wtf` files are updated if they exist (TBC and WotLK). Otherwise, `realmlist.wtf` beside `Wow.exe` is used (vanilla).

## Configuration

Realms are stored in `realms.toml` beside the executable. The file is created when you add your first realm or when one is found on your network.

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

The `.hearthstoned` folder holds cached icons and the app's notes, such as which realms you removed so that the LAN scan does not add them again. Delete a cached icon to download it again. An empty file there marks a website without a usable icon, which is tried again after 7 days.

> [!NOTE]
> A realm offline for more than 7 days is deleted from `realms.toml` at the next check, as long as at least one other realm is reachable.

## Network activity

On start, Hearthstoned:

- scans for servers by connecting to port `3724` on the addresses in **Settings**, if the scan is on:
  - by default, the 254 addresses around each private IPv4 address of your computer, such as `10.7.0.X`
  - or the ones you enter, such as `10.7.1.X, 10.7.2.X`; `X` stands for every number and can replace the last two, so `10.7.X.X` is about 65,000 addresses and takes about 6 minutes
  - only private addresses (`10.*`, `172.16.*` to `172.31.*`, `192.168.*`) are accepted
- connects to each saved realm to check its status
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

With `cargo run`, the app's folder is `target/debug`, so put test files such as `realms.toml` there.

| File           | Contents                                          |
| -------------- | ------------------------------------------------- |
| `src/main.rs`  | Window, realm list and startup tasks              |
| `src/form.rs`  | Add and edit form                                 |
| `src/realm.rs` | Config parsing, LAN scan, status checks, realmlist |
| `src/store.rs` | Saving `realms.toml` and the app's state          |
| `src/icon.rs`  | Icon download and cache                           |
| `src/launcher.rs` | Linux launcher entry and icon                  |
