#!/usr/bin/env bash
set -eu

if [[ "$(uname -s)" != Linux ]]; then
    echo "not_run: linux-stand requires Linux"
    exit 0
fi

probe() {
    local label=$1 value
    shift
    printf '\n[%s]\n' "$label"
    if command -v "$1" >/dev/null 2>&1 && value=$(timeout 4s "$@" 2>/dev/null) && [[ -n "$value" ]]; then
        printf '%s\n' "$value"
    else
        printf 'unavailable\n'
    fi
}

describe() {
    printf 'UTC=%s\nkernel=%s\n' "$(date -u +%FT%TZ)" "$(uname -srm)"
    printf 'session=%s\ndesktop=%s\nwayland_display=%s\nx_display=%s\n' \
        "${XDG_SESSION_TYPE:-unknown}" "${XDG_CURRENT_DESKTOP:-unknown}" \
        "${WAYLAND_DISPLAY:-unset}" "${DISPLAY:-unset}"
    printf 'IME modules: GTK=%s Qt=%s XMODIFIERS=%s\n' \
        "${GTK_IM_MODULE:-unset}" "${QT_IM_MODULE:-unset}" "${XMODIFIERS:-unset}"

    probe "OS" grep -E '^(ID|VERSION_ID|PRETTY_NAME)=' /etc/os-release
    probe "Display server and compositor processes" bash -c \
        'ps -eo comm= | grep -Ex "gnome-shell|kwin_wayland|kwin_x11|sway|Hyprland|weston|wayfire|labwc|Xorg|Xvfb"'
    probe "PCI GPUs and kernel drivers" lspci -nnk -d '::03xx'
    probe "Vulkan devices and drivers" vulkaninfo --summary

    if [[ -n "${WAYLAND_DISPLAY:-}" ]]; then
        probe "Wayland outputs and refresh" wayland-info
        case "${XDG_CURRENT_DESKTOP:-${XDG_SESSION_DESKTOP:-}}" in
            *GNOME*) probe "Mutter modes and logical monitor scale" gdbus call --session \
                --dest org.gnome.Mutter.DisplayConfig --object-path /org/gnome/Mutter/DisplayConfig \
                --method org.gnome.Mutter.DisplayConfig.GetCurrentState ;;
            *KDE*) probe "KWin modes and scale" kscreen-doctor -o ;;
            *Hyprland*) probe "Hyprland modes and scale" hyprctl monitors ;;
            *) probe "Compositor output modes and scale" wlr-randr ;;
        esac
    elif [[ -n "${DISPLAY:-}" ]]; then
        wm=$(timeout 4s xprop -root _NET_SUPPORTING_WM_CHECK 2>/dev/null | awk '/window id #/{print $NF}')
        probe "X11 window manager" xprop -id "${wm:-0}" _NET_WM_NAME
        probe "X11 modes, refresh and transform" xrandr --current --verbose
        probe "X11 font DPI" bash -c 'xrdb -query | grep -i "^Xft.dpi:"'
        probe "GL renderer and driver" glxinfo -B
    else
        printf '\n[Display probes]\nnot_run: neither WAYLAND_DISPLAY nor DISPLAY is set\n'
    fi

    probe "GNOME input sources" gsettings get org.gnome.desktop.input-sources sources
    probe "IBus engine" ibus engine
    probe "IBus installed engines" ibus list-engine
    probe "Fcitx5 active input method" fcitx5-remote -n
}

if [[ $# -eq 0 ]]; then
    describe
else
    output=$1
    mkdir -p "$(dirname "$output")"
    temp=$(mktemp "$output.XXXXXX")
    trap 'rm -f -- "$temp"' EXIT
    trap 'exit 1' HUP INT TERM
    describe >"$temp"
    mv -f -- "$temp" "$output"
    cat "$output"
fi
