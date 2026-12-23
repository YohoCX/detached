# Detached shell integration for zsh.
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
# Detached starts zsh with ZDOTDIR pointing here and the previous value in
# DETACHED_USER_ZDOTDIR (empty: ZDOTDIR was not set). This file gives ZDOTDIR
# back, reads the user's .zshenv and, in an interactive shell, adds hooks that
# write OSC 133 (A before the prompt, B after it, C before a command, D;<status>
# after it) and OSC 7 (the current directory) to the terminal. zsh then reads
# the user's .zprofile, .zshrc and .zlogin from the restored ZDOTDIR.

# Read again in the same shell: nothing to do.
(( ${+__detached_integrated} )) && return
typeset -g __detached_integrated=1

if [[ -n ${DETACHED_USER_ZDOTDIR-} ]]; then
  export ZDOTDIR=$DETACHED_USER_ZDOTDIR
else
  unset ZDOTDIR
fi
unset DETACHED_USER_ZDOTDIR

if [[ -r ${ZDOTDIR:-$HOME}/.zshenv ]]; then
  source ${ZDOTDIR:-$HOME}/.zshenv
fi

if [[ -o interactive ]]; then
  # Set by preexec: the next precmd reports the end of a command.
  typeset -g __detached_ran=
  typeset -g __detached_mark_b=$'%{\e]133;B\a%}'

  # zsh gives every precmd hook the status of the command line in $?.
  __detached_precmd() {
    local code=$?
    emulate -L zsh
    if [[ -n $__detached_ran ]]; then
      __detached_ran=
      printf '\e]133;D;%s\a' $code 2>/dev/null >/dev/tty
      printf '\e]2;\a' 2>/dev/null >/dev/tty
    fi
    __detached_cwd
    printf '\e]133;A\a' 2>/dev/null >/dev/tty
    __detached_mark
    # A theme may set PS1 in its own precmd: B is added again by the last hook.
    precmd_functions=(${precmd_functions:#__detached_last} __detached_last)
    return $code
  }

  __detached_last() {
    local code=$?
    __detached_mark
    return $code
  }

  # B goes after the prompt text. A stays out of PS1: it is written by precmd.
  __detached_mark() {
    emulate -L zsh
    [[ $PS1 == *$__detached_mark_b ]] || PS1+=$__detached_mark_b
  }

  __detached_preexec() {
    emulate -L zsh
    __detached_ran=1
    printf '\e]133;C\a' 2>/dev/null >/dev/tty
    printf '\e]2;%s\a' "${1%%$'\n'*}" 2>/dev/null >/dev/tty
  }

  __detached_cwd() {
    emulate -L zsh
    setopt no_multibyte
    local i c out=
    for (( i = 1; i <= $#PWD; i++ )); do
      c=$PWD[i]
      if [[ $c == [A-Za-z0-9/._~-] ]]; then
        out+=$c
      else
        printf -v c '%%%02X' "'$c"
        out+=$c
      fi
    done
    printf '\e]7;file://%s%s\a' $HOST $out 2>/dev/null >/dev/tty
  }

  autoload -Uz add-zsh-hook
  precmd_functions=(__detached_precmd ${precmd_functions:#__detached_precmd} __detached_last)
  add-zsh-hook preexec __detached_preexec
fi
