//! Bundled shell integration scripts for zsh, bash and fish.

use kernel::pty::ShellScripts;

pub(super) const SCRIPTS: ShellScripts = ShellScripts {
    zsh: include_str!("zsh/.zshenv"),
    bash: include_str!("bash/detached.bash"),
    fish: include_str!("fish/vendor_conf.d/detached.fish"),
};
