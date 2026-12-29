#!/usr/bin/env bash
set -euo pipefail

if ! docker version --format '{{.Server.Version}}' >/dev/null 2>&1; then
    echo "Start Docker and make its server available to run the Linux check." >&2
    exit 1
fi

root=$(cd "$(dirname "$0")/.." && pwd -P)
out="$root/target/linux-qa"
log=${LINUX_CHECK_LOG:-"$out/check-docker.log"}
mkdir -p "$out" "$(dirname "$log")"
archive=$(mktemp "$out/source.XXXXXX")
transcript=
finish() {
    rm -f -- "$archive"
    if [[ -n "$transcript" ]]; then
        mv -f -- "$transcript" "$log"
    fi
}
trap finish EXIT
trap 'exit 1' HUP INT TERM
transcript=$(mktemp "$log.XXXXXX")

git -C "$root" ls-files -z --cached --others --exclude-standard -- . ':!target' |
    while IFS= read -r -d '' path; do
        if [[ -e "$root/$path" || -L "$root/$path" ]]; then
            printf '%s\0' "$path"
        fi
    done |
    COPYFILE_DISABLE=1 tar -C "$root" --no-xattrs --null -T - -cf "$archive"

image=docker.io/library/ubuntu:24.04@sha256:73b999393d07f2bf65a40373778a44dc9a6d54ad7718d29247d8ff9413c4d6a8
set -- --rm --init -i -e "RUST_TEST_THREADS=${RUST_TEST_THREADS:-3}"
total=$(docker info --format '{{.MemTotal}}')
# A build that takes too much must not end the other containers.
set -- "$@" --memory "$((total * 4 / 5))" --memory-swap -1
if ((total < 8 * 1024 ** 3)); then
    # The linker of the app's tests fits in Docker's default 4 GB only alone and without debug info.
    set -- "$@" -e "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-1}" -e CARGO_PROFILE_DEV_DEBUG=0 \
        -e RUSTFLAGS=-Clink-arg=-fuse-ld=lld
else
    set -- "$@" -e "CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS:-3}"
fi
if [[ -n "${DOCKER_PLATFORM:-}" ]]; then
    set -- "$@" --platform "$DOCKER_PLATFORM"
fi

printf 'Checking worktree at %s in %s (%s). Log %s\n' \
    "$(git -C "$root" rev-parse HEAD)" "$image" "${DOCKER_PLATFORM:-native architecture}" "$log" |
    tee "$transcript"

status=0
docker run "$@" "$image" bash -euc '
    useradd -m -s /bin/bash detached-check
    install -d -o detached-check -g detached-check /src
    cd /src
    tar -xf - --no-same-owner --no-same-permissions
    chown -R detached-check:detached-check /src

    export DEBIAN_FRONTEND=noninteractive
    apt-get update
    apt-get install -y --no-install-recommends build-essential ca-certificates curl git jq \
        libfontconfig-dev lld libwayland-dev libxkbcommon-x11-dev libx11-xcb-dev libzstd-dev \
        libvulkan1 mesa-utils mesa-vulkan-drivers pciutils pkg-config procps python3 vulkan-tools \
        x11-utils x11-xserver-utils xauth xvfb xz-utils zsh

    runuser -u detached-check -- bash scripts/check-linux.sh
' <"$archive" 2>&1 | tee -a "$transcript" || status=$?

{
    printf '\n=== check-linux-docker summary ===\n'
    if [[ "$status" -eq 0 ]]; then
        printf 'pass: linux make check check-screens (fmt, structure, clippy, workspace tests, screens)\n'
        printf 'pass: linux make smoke under Xvfb\n'
    else
        printf 'fail: linux container check exited %s\n' "$status"
    fi
    printf 'not_run: baseline ratchet (exported source archive has no git history)\n'
    printf 'not_run: real Linux display, GPU compositor and IME (Docker runs under Xvfb)\n'
    printf 'not_run: macOS e2e-app and drive (Linux container)\n'
    printf 'not_run: Windows checks (Linux container)\n'
    printf 'log: %s\n' "$log"
} | tee -a "$transcript"

exit "$status"
