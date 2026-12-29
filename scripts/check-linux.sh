#!/usr/bin/env bash
set -euo pipefail

if [[ "$(uname -s)" != Linux ]]; then
    echo "not_run: check-linux requires Linux (use make check-linux-docker from macOS)"
    exit 0
fi

if [[ $(id -u) -eq 0 ]]; then
    echo "Run the Linux check as an unprivileged user." >&2
    exit 1
fi

export PATH="$HOME/.cargo/bin:$HOME/zig:$PATH"
curl -fsSL https://sh.rustup.rs -o "$HOME/rustup.sh"
sh "$HOME/rustup.sh" -y --no-modify-path --default-toolchain none

zig_version=$(sed -n 's/^const ZIG_VERSION: &str = "\([^"]*\)";$/\1/p' crates/app/build.rs)
arch=$(uname -m)
metadata=$(curl -fsSL https://ziglang.org/download/index.json |
    jq -ec --arg version "$zig_version" --arg platform "$arch-linux" '.[$version][$platform] // empty')
url=$(jq -er '.tarball' <<<"$metadata")
sum=$(jq -er '.shasum' <<<"$metadata")
curl -fsSL "$url" -o "$HOME/zig.tar.xz"
printf '%s  %s\n' "$sum" "$HOME/zig.tar.xz" | sha256sum -c
mkdir -p "$HOME/zig"
tar -xf "$HOME/zig.tar.xz" --strip-components=1 -C "$HOME/zig"
rm -f "$HOME/zig.tar.xz"
rustc --version
zig version

export GHOSTTY_VT_DIR=$PWD/target/ghostty-vt
make check check-screens
xvfb-run -a make smoke
