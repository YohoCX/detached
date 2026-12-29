//! Shells run by a script: what they are given to run.

use super::{Cmd, Next, Parser, commands, name};

impl Parser {
    /// `sh -c script`, a script on its input, or a script's file.
    pub(super) fn shell(&mut self, mut cmd: Cmd, next: Next) {
        let flags = cmd.words[1..].iter().take_while(|w| w.starts_with('-'));
        let script = 1 + flags.clone().count();
        let inline = flags
            .clone()
            .any(|w| !w.starts_with("--") && w.contains('c'));
        // It only looks whether the script can be read.
        if flags.clone().any(|w| w == "-n") {
            return self.push(cmd, next);
        }
        match cmd.words.get(script).cloned() {
            Some(text) if inline => _ = self.nest_at(&text, next, cmd.via),
            Some(file) => {
                cmd.words.drain(..script);
                cmd.words[0] = file.rsplit('/').next().unwrap_or(&file).to_string();
                self.push(cmd, next);
            }
            None => _ = self.nest_at(&cmd.stdin, next, cmd.via),
        }
    }

    /// What the pipe `from` gives to a shell after it, where the script tells.
    pub(super) fn printed(&self, from: &str) -> Option<String> {
        let all = commands(from, &self.place.at.dir);
        let text = match all.first()?.words.first()?.as_str() {
            "echo" | "printf" => {
                let words = all[0].words[1..].iter().filter(|w| !w.starts_with('-'));
                let text = words.cloned().collect::<Vec<_>>().join(" ");
                text.replace("\\n", "\n")
            }
            "cat" if all[0].words.len() == 1 => all[0].stdin.clone(),
            _ => return None,
        };
        match &all[1..] {
            [] => Some(text),
            [by] if by.words.first()? == "base64" && by.has(&["-d", "-D", "--decode"]) => {
                String::from_utf8(crate::base64::decode(text.trim()).ok()?).ok()
            }
            _ => None,
        }
    }

    /// `cmd /c script`, and `powershell` with a script, an encoded one or a script's file.
    pub(super) fn windows_shell(&mut self, mut cmd: Cmd, next: Next) {
        let is_cmd = cmd.words[0] == "cmd";
        let mut after = String::new();
        for at in 1..cmd.words.len() {
            let word = &cmd.words[at];
            let flag = word.trim_start_matches(['/', '-']).to_lowercase();
            let is_flag = word.starts_with(['/', '-']) && !flag.is_empty();
            let rest = || cmd.words[at + 1..].join(" ");
            let script = if is_cmd {
                (is_flag && ["c", "k"].contains(&&*flag)).then(rest)
            } else if is_flag && "command".starts_with(&flag) {
                Some(rest())
            } else if is_flag && (flag == "ec" || "encodedcommand".starts_with(&flag)) {
                decoded(&rest())
            } else if !is_flag && word.to_lowercase().ends_with(".ps1") {
                cmd.words.drain(..at);
                cmd.words[0] = name(&cmd.words[0]);
                break;
            } else {
                // The value of a flag is no command.
                let own = !is_flag && (after.is_empty() || after.starts_with("no"));
                (own || word.contains(' ')).then(|| cmd.words[at..].join(" "))
            };
            if let Some(script) = script {
                self.nest_at(&script, next, cmd.via);
                return;
            }
            after = if is_flag { flag } else { String::new() };
        }
        self.push(cmd, next);
    }
}

/// The script of `powershell -EncodedCommand`: Base64 of UTF-16.
fn decoded(text: &str) -> Option<String> {
    let bytes = crate::base64::decode(text.trim()).ok()?;
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b));
    String::from_utf16(&units.collect::<Vec<_>>()).ok()
}
