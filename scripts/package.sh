#!/bin/sh
# Builds desktop packages, or with "relay" builds the Linux relay packages.
set -eu
cd "$(dirname "$0")/.."

out=$PWD/target/package
if [ "${1:-}" = relay ]; then
  [ "$(uname -s)" = Linux ] || { echo "Relay packages require Linux." >&2; exit 1; }
  version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
  arch=$(dpkg --print-architecture)
  src=crates/server/packaging
  out=$PWD/target/relay-package
  root=$out/deb
  rm -rf "$out"
  cargo build --locked --release --target-dir target -p detached-server
  mkdir -p "$root/DEBIAN"
  install -Dm755 target/release/detached-server "$root/usr/bin/detached-server"
  install -Dm644 "$src/detached-server@.service" "$root/usr/lib/systemd/system/detached-server@.service"
  install -m755 "$src/postinst" "$src/prerm" "$src/postrm" "$root/DEBIAN/"
  cat > "$root/DEBIAN/control" <<EOF
Package: detached-server
Version: $version
Architecture: $arch
Maintainer: w-devs.com
Section: net
Priority: optional
Depends: libc6 (>= 2.35), libgcc-s1, systemd
Description: Owner-operated iroh relay for Detached
EOF
  dpkg-deb --root-owner-group --build "$root" "$out/Detached-server-$version-linux-$arch.deb"
  docker build -f crates/server/Dockerfile --build-arg "VERSION=$version" \
    --tag "detached-server:$version" "$root/usr/bin"
  docker save -o "$out/Detached-server-$version-docker.tar" "detached-server:$version"
  gzip "$out/Detached-server-$version-docker.tar"
  rm -rf "$root"
  ls -l "$out"
  exit
fi

version=0.11.8
[ "$(cargo packager --version 2>/dev/null)" = "cargo-packager $version" ] ||
  cargo install cargo-packager --version "$version" --locked
rm -rf "$out"
# From crates/app: the packager looks for config files under the working directory.
package() { (cd crates/app && cargo packager --release -o "$out" "$@"); }

case "$(uname -s)" in
Darwin)
  # Signed here, not by the packager, which always asks Apple for a secure timestamp.
  if security find-identity -v -p codesigning | grep -q '"Detached Dev"'; then
    identity="Detached Dev"
  else
    echo "warning: no valid \"Detached Dev\" identity (see make sign-setup): signing ad-hoc." >&2
    identity=-
  fi
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  for arch in arm64:aarch64 x64:x86_64; do
    target=${arch#*:}-apple-darwin
    arch=${arch%:*}
    # One target and binary at a time: each LTO link peaks near 6 GB, more than a CI runner holds twice.
    cargo build --release -p detached-app --target "$target" --bin detached-cli
    cargo build --release -p detached-app --target "$target" --bin detached
    package --target "$target" -f app
    mkdir "$out/$arch"
    mv "$out/Detached.app" "$out/$arch/"
    # The packager cannot set the rank: Owner makes Detached the default app for its file types.
    plist="$out/$arch/Detached.app/Contents/Info.plist"
    for i in $(seq 0 $(($(plutil -extract CFBundleDocumentTypes raw "$plist") - 1))); do
      /usr/libexec/PlistBuddy -c "Add :CFBundleDocumentTypes:$i:LSHandlerRank string Owner" "$plist"
    done
    # Nested code is signed before the bundle that holds it.
    codesign --force --options runtime -s "$identity" "$out/$arch/Detached.app/Contents/MacOS/detached-cli"
    codesign --force --options runtime -s "$identity" "$out/$arch/Detached.app"
    ditto -c -k --keepParent "$out/$arch/Detached.app" "$out/Detached-macos-$arch.zip"
    # Cargo's detached.dSYM is a link to deps/detached-<hash>.dSYM.
    cp -RL "target/$target/release/detached.dSYM" "$out/$arch/"
    ditto -c -k --keepParent "$out/$arch/detached.dSYM" "$out/Detached-macos-$arch-dSYM.zip"
  done
  ;;
MINGW* | MSYS* | CYGWIN*)
  cargo build --release -p detached-app
  package -f nsis
  mv "$out"/*-setup.exe "$out/Detached-windows-x64-setup.exe"
  ;;
*)
  cargo build --release -p detached-app
  # appimagetool rejects an AppRun others cannot execute; the packager downloads it as 0764.
  tools="${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage"
  mkdir -p "$tools"
  [ -f "$tools/AppRun-x86_64" ] || curl -fsSL -o "$tools/AppRun-x86_64" \
    https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-x86_64
  chmod 755 "$tools/AppRun-x86_64"
  package -f deb,appimage
  mv "$out"/*.deb "$out/Detached-linux-amd64.deb"
  mv "$out"/*.AppImage "$out/Detached-linux-x86_64.AppImage"
  ;;
esac
ls -l "$out"
