# Detached shell integration for bash.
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
# Detached starts an interactive bash as `bash --rcfile <this file>`: a login
# bash reads no rcfile, so a login shell gets DETACHED_BASH_LOGIN=1 instead of
# -l. This file takes the variable out, reads the user's start files in the
# order bash itself would (login: /etc/profile, then the first of
# ~/.bash_profile, ~/.bash_login and ~/.profile; otherwise ~/.bashrc) and adds
# hooks that write OSC 133 (A before the prompt, B after it, C before a command,
# D;<status> after it) and OSC 7 (the current directory) to the terminal.
#
# C comes from PS0 on bash 4.4 and later: bash writes PS0 only for a line it
# accepts, so an empty line, a key bound with `bind -x` and a completion get no
# C. PS0 also disarms the DEBUG trap, the source of C for older bash and for a
# line that bypasses PS0 (edit-and-execute-command). bash runs the trap for every
# command of PROMPT_COMMAND, every part of a pipeline, a `bind -x` key, a
# completion and a signal trap at the prompt. It writes C only while it is
# armed, from the end of the prompt hooks to the first command of the line,
# and on bash 4.4 and later not while readline holds the terminal out of
# canonical mode.
# Marks go to /dev/tty, not to stdout: `exec > f` at the prompt moves stdout,
# and a compound command such as `for ... done > f` has its redirection in
# place before its first trap.
#
# PROMPT_COMMAND, PS1 and PS0 may be exported. The hooks added to them expand
# through the array __detached_on, which bash never exports, so a child process
# gets the user's values with hooks that expand to nothing.

# Read again in the same shell: nothing to do.
[ -n "${__detached_integrated-}" ] && return 0
__detached_integrated=1

if [ -n "${DETACHED_BASH_LOGIN-}" ]; then
  unset DETACHED_BASH_LOGIN
  [ -r /etc/profile ] && . /etc/profile
  if [ -r "$HOME/.bash_profile" ]; then
    . "$HOME/.bash_profile"
  elif [ -r "$HOME/.bash_login" ]; then
    . "$HOME/.bash_login"
  elif [ -r "$HOME/.profile" ]; then
    . "$HOME/.profile"
  fi
else
  unset DETACHED_BASH_LOGIN
  [ -r "$HOME/.bashrc" ] && . "$HOME/.bashrc"
fi

case $- in
  *i*) ;;
  *) return 0 ;;
esac

# Set by C: the next prompt reports the end of a command.
__detached_ran=
# 1 from the end of the prompt hooks to the first command of the line.
__detached_armed=
# Set when the terminal is already out of canonical mode before readline takes
# it: the trap then cannot tell readline's mode from the line's.
__detached_raw=
# Element 1 is set and empty: see the first hook of PROMPT_COMMAND.
__detached_on=(1 '')
__detached_mark_b='${__detached_on:+\[\e]133;B\a\]}'
# The subscript only notes the command and disarms the trap: element 1 is empty.
__detached_mark_c='${__detached_on:+${__detached_on[__detached_ran=1, __detached_armed=0, 1]-}\e]133;C\a}'
__detached_ps0=
if (( BASH_VERSINFO[0] > 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] >= 4) )); then
  __detached_ps0=1
fi
# Without prompt expansion the hooks can neither hide in a child nor use PS0:
# a plain B, and C from the trap alone.
if ! shopt -q promptvars; then
  __detached_mark_b='\[\e]133;B\a\]'
  __detached_ps0=
fi
# A DEBUG trap set by the start files runs after this one.
__detached_user_debug=

# First in PROMPT_COMMAND: $? is still the status of the command line.
__detached_prompt() {
  local code=$?
  __detached_armed=
  if [ -n "$__detached_ran" ]; then
    __detached_ran=
    printf '\e]133;D;%s\a' "$code" 2>/dev/null >/dev/tty
  fi
  return $code
}

# Last in PROMPT_COMMAND: a theme may have set PS1 and PS0 before it.
__detached_last() {
  local code=$?
  __detached_cwd
  printf '\e]133;A\a' 2>/dev/null >/dev/tty
  case $PS1 in
    *"$__detached_mark_b") ;;
    *) PS1=$PS1$__detached_mark_b ;;
  esac
  if [ -n "$__detached_ps0" ]; then
    case ${PS0-} in
      *"$__detached_mark_c") ;;
      *) PS0=${PS0-}$__detached_mark_c ;;
    esac
  fi
  if [ -n "$__detached_ps0" ]; then
    case $(stty -a </dev/tty 2>/dev/null) in
      *-icanon*) __detached_raw=1 ;;
      *) __detached_raw= ;;
    esac
  fi
  __detached_armed=1
  return $code
}

# $1 is the $_ of the trap: the trap ends with it, so $_ stays the user's.
__detached_debug() {
  local code=$?
  case $BASH_COMMAND in
    # edit-and-execute-command: readline runs `fc -e` and then redraws the
    # prompt without PROMPT_COMMAND. With PS0 the trap stays armed for the next
    # edit (armed 2 skips the edited commands), and a line typed with `fc -e`
    # already has C from PS0 (armed 0). Older bash cannot tell the edited
    # commands from the next typed line without a subshell: it disarms, and
    # that line runs without C.
    'fc -e '*)
      if [ "$__detached_armed" != 0 ]; then
        if [ -n "$__detached_ps0" ]; then
          __detached_armed=2
        else
          __detached_armed=
        fi
        __detached_ran=1
        printf '\e]133;C\a' 2>/dev/null >/dev/tty
      fi
      ;;
  esac
  if [ "$__detached_armed" = 1 ]; then
    case $BASH_COMMAND in
      # An empty line or Ctrl-C at the prompt runs PROMPT_COMMAND straight away.
      *__detached_prompt*) __detached_armed= ;;
      'fc -e '*) ;;
      *)
        # With PS0 the trap stays armed this far only for a `bind -x` key, a
        # completion or a signal trap at the prompt: readline holds the
        # terminal for them and gives it back before a line runs. bash older
        # than 4.4 gets no such check: a subshell in the trap splits a pipeline
        # whose first part is a compound command into two process groups.
        local held=
        if [ -n "$__detached_ps0" ]; then
          case $__detached_raw$(stty -a </dev/tty 2>/dev/null) in
            [!1]*-icanon*) held=1 ;;
          esac
        fi
        if [ -z "$held" ]; then
          __detached_armed=
          __detached_ran=1
          printf '\e]133;C\a' 2>/dev/null >/dev/tty
        fi
        ;;
    esac
  fi
  # With extdebug a non-zero status skips the command: only the user's trap may.
  [ -n "$__detached_user_debug" ] && return $code
  return 0
}

__detached_cwd() {
  local LC_ALL=C path=$PWD out= i c n
  case $path in
    *[!A-Za-z0-9/._~-]*)
      for (( i = 0; i < ${#path}; i++ )); do
        c=${path:i:1}
        case $c in
          [A-Za-z0-9/._~-]) out=$out$c ;;
          *)
            # A byte above 0x7f comes out negative where char is signed.
            printf -v n '%d' "'$c"
            (( n < 0 )) && (( n += 256 ))
            printf -v c '%%%02X' "$n"
            out=$out$c
            ;;
        esac
      done
      ;;
    *) out=$path ;;
  esac
  printf '\e]7;file://%s%s\a' "$HOSTNAME" "$out" 2>/dev/null >/dev/tty
}

# In a child the first hook expands to nothing through a command substitution
# that keeps $? for the user's hooks.
__detached_hook_first='${__detached_on:+__detached_prompt}${__detached_on[1]-$(exit $?)}'
__detached_hook_last='${__detached_on:+__detached_last}'
# bash 5.1 runs every element of an array PROMPT_COMMAND; older bash only the
# first, which the string form wraps. The user's element 0 stays element 0:
# bash-preexec 0.6 removes its install code only from there.
if (( BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1) )) &&
  [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == "declare -a"* ]]; then
  PROMPT_COMMAND[0]=$__detached_hook_first$'\n'${PROMPT_COMMAND[0]-}
  PROMPT_COMMAND+=("$__detached_hook_last")
elif [ -n "${PROMPT_COMMAND-}" ]; then
  PROMPT_COMMAND=$__detached_hook_first$'\n'$PROMPT_COMMAND$'\n'$__detached_hook_last
else
  PROMPT_COMMAND=$__detached_hook_first$'\n'$__detached_hook_last
fi
unset __detached_hook_first __detached_hook_last

__detached_take_trap() {
  __detached_user_debug=${2-}
}
__detached_user_trap=$(trap -p DEBUG)
if [ -n "$__detached_user_trap" ]; then
  eval "__detached_take_trap ${__detached_user_trap#trap }"
fi
unset __detached_user_trap
unset -f __detached_take_trap
# The user's trap skips the hooks of Detached: one that times commands from its
# trap to its PROMPT_COMMAND would restart at the last hook, at the prompt.
if [ -n "$__detached_user_debug" ]; then
  trap '__detached_debug "$_"'$'\n''case $BASH_COMMAND in *__detached_on:+__detached_*) ;; *)'$'\n'"$__detached_user_debug"$'\n'';; esac' DEBUG
else
  trap '__detached_debug "$_"' DEBUG
fi
