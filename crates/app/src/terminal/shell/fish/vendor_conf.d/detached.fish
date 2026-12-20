# Detached shell integration for fish.
#
# MIT License
#
# Copyright (c) 2026 Dmitriy Basenko
#
# Permission is hereby granted, free of charge, to any person obtaining a copy
# of this software and associated documentation files (the "Software"), to deal
# in the Software without restriction, including without limitation the rights
# to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
# copies of the Software, and to permit persons to whom the Software is
# furnished to do so, subject to the following conditions:
#
# The above copyright notice and this permission notice shall be included in all
# copies or substantial portions of the Software.
#
# THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
# IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
# FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
# AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
# LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
# OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
# SOFTWARE.
#
# Detached starts fish with the parent of this file's fish/ directory first in
# XDG_DATA_DIRS. This file takes that entry out again and, in an interactive
# shell, writes only the marks fish does not write itself. fish 4 writes OSC 133
# (A before the prompt, C before a command, D;<status> after it) unless the
# mark-prompt feature is turned off, and OSC 7 (the current directory). Older
# fish gets both from here.

set -l __detached_dirs (string split : -- "$XDG_DATA_DIRS")
set -l __detached_own (path dirname (path dirname (path dirname (status current-filename))) 2>/dev/null)
if test -z "$__detached_own"
    # `path` came with fish 3.5.
    set __detached_own (string replace -r '/fish/vendor_conf\.d/[^/]*$' '' -- (status current-filename))
end
if test "$__detached_dirs[1]" = "$__detached_own"
    set -e __detached_dirs[1]
    set -l __detached_rest (string join : -- $__detached_dirs)
    # Unset and the XDG default are the same: Detached adds the default when there was no value.
    if test -z "$__detached_rest"; or test "$__detached_rest" = /usr/local/share:/usr/share
        set -e XDG_DATA_DIRS
    else
        set -gx XDG_DATA_DIRS $__detached_rest
    end
end

status is-interactive; or return
set -q __detached_integrated; and return
set -g __detached_integrated 1

set -l __detached_major (string match -r '^\d+' -- $version)
set -q __detached_major[1]; or set __detached_major 0

# 0 - on, 1 - off, 2 - this fish has no such feature: fish 4 before it marked
# prompts with no way to turn that off.
status test-feature mark-prompt 2>/dev/null
if test $status -eq 1; or test $__detached_major -lt 4
    function __detached_prompt --on-event fish_prompt
        printf '\e]133;A\a' 2>/dev/null >/dev/tty
    end

    function __detached_preexec --on-event fish_preexec
        printf '\e]133;C\a' 2>/dev/null >/dev/tty
    end

    function __detached_postexec --on-event fish_postexec
        printf '\e]133;D;%s\a' $status 2>/dev/null >/dev/tty
    end
end

if test $__detached_major -lt 4
    function __detached_cwd --on-event fish_prompt
        printf '\e]7;file://%s%s\a' $hostname (string escape --style=url -- $PWD) 2>/dev/null >/dev/tty
    end
end
