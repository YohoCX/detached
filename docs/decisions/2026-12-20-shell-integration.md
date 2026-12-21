# Shell integration in the terminal

2026-12-20, ported from shellio's ADR-0058 and scripts (MIT, `LICENSE-shellio.txt` beside the copies).

- An interactive zsh, bash or fish started by the terminal gets Detached's script: zsh through
  `ZDOTDIR` (the user's value kept in `DETACHED_USER_ZDOTDIR` and restored first), bash and fish
  through their own startup hooks. The user's startup files still load.
- The scripts emit OSC 133 (prompt, input, command start, end with status) and OSC 7 (the directory,
  percent-encoded, with the host). The terminal accepts OSC 7 only for an empty host, `localhost` or
  its own hostname.
- `Session::cwd` follows `cd`, `running()` follows OSC 133 on hosted, broker and remote terminals,
  and a new terminal opened from one starts in its directory.
- Prompt redraw on resize (`shell_redraws_prompt`); the scrollback is capped by lines, not bytes.
- Tests run real shells on a temp `HOME` and skip a shell that is not installed; the zsh test sets
  `skip_global_compinit`, since Ubuntu's global zshrc stops on compinit's insecure-directories prompt.

Why: a new terminal, `running()` and the tab need the live directory and command state, which only the shell knows exactly.

Rejected: editing the user's own startup files.
