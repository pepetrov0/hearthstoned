#!/bin/sh
# Installs the latest Hearthstoned release on Linux, into /usr/local or $PREFIX.
set -eu

# A function, so that a download cut short runs nothing.
main() {
    prefix=${PREFIX:-/usr/local}
    url=https://github.com/pepetrov0/hearthstoned/releases/latest/download/hearthstoned-linux-x86_64.tar.gz

    if [ "$(uname -sm)" != "Linux x86_64" ]; then
        echo "There is only a Linux x86_64 build, not one for $(uname -sm)." >&2
        exit 1
    fi

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    echo "Downloading $url"
    curl -fL --proto '=https' --proto-redir '=https' -o "$tmp/app.tar.gz" "$url"
    # Releases for the game folder hold only the program, without bin and share.
    if ! tar -tzf "$tmp/app.tar.gz" bin/hearthstoned share >/dev/null 2>&1; then
        echo "The latest release cannot be installed this way." >&2
        exit 1
    fi

    sudo=
    if ! mkdir -p "$prefix/bin" "$prefix/share" 2>/dev/null ||
        [ ! -w "$prefix/bin" ] || [ ! -w "$prefix/share" ]; then
        echo "Installing into $prefix needs root."
        sudo=sudo
        sudo mkdir -p "$prefix"
    fi
    $sudo tar -xzf "$tmp/app.tar.gz" -C "$prefix" bin/hearthstoned share
    echo "Installed $prefix/bin/hearthstoned"

    old=${XDG_DATA_HOME:-$HOME/.local/share}/applications/hearthstoned.desktop
    if grep -q '^Exec="/' "$old" 2>/dev/null; then
        echo "Delete $old, or the launcher keeps starting the older version."
    fi
}

main
