use detached_core::plugins::{Plugin, Scope, Secret};

pub(super) fn prompt(plugin: &Plugin, local: bool) -> (String, String) {
    let mut commands: Vec<String> = plugin
        .manifest
        .commands()
        .map(|c| format!("{c:?}"))
        .collect();
    let binaries = plugin.manifest.binaries();
    if local {
        if let Some(bin) = detached_core::plugins::catalog::select_binary(binaries) {
            commands.push(format!("Binary: {}", bin.url));
        }
    } else {
        for (target, bin) in binaries {
            commands.push(format!("Binary ({target}): {}", bin.url));
        }
    }
    let commands = commands.join("\n");
    let title = if commands.is_empty() {
        format!("Allow {}'s skills and playbooks?", plugin.manifest.name)
    } else {
        format!("Allow {} to run code?", plugin.manifest.name)
    };
    let machine = if local { "this machine" } else { "the host" };
    let scope_label = match plugin.scope {
        Scope::Global => "global",
        Scope::Workspace(_) => "workspace",
    };
    let mut extra = String::new();
    append_section(
        &mut extra,
        "Hooks",
        plugin
            .manifest
            .hooks
            .iter()
            .map(|h| format!("{}: {}", h.id, h.on.join(", "))),
    );
    append_section(
        &mut extra,
        "Secrets",
        plugin.manifest.secrets.iter().map(Secret::summary),
    );
    if !plugin.manifest.files.is_empty() {
        let mut names = Vec::new();
        for handler in &plugin.manifest.files {
            for ext in &handler.extensions {
                names.push(format!(".{ext}"));
            }
            for name in &handler.names {
                names.push(name.clone());
            }
        }
        append_section(
            &mut extra,
            "Files",
            [
                "Sends requests with your secrets to addresses you allow".into(),
                format!("Reads {} files you open", names.join(", ")),
            ],
        );
    }
    append_section(&mut extra, "Skills", plugin.skills.iter().cloned());
    append_section(&mut extra, "Playbooks", plugin.playbooks.iter().cloned());

    let detail = if commands.is_empty() {
        format!(
            "{} ({scope_label}) provides agent skills or playbooks on {machine}. Review its files before allowing agents to load them.{extra}",
            plugin.manifest.id,
        )
    } else {
        format!(
            "{} ({scope_label}) runs code as you on {machine}. It can read, change and send anything your account can.\n\n{commands}{extra}\n\nPrograms on PATH can change independently of these files.",
            plugin.manifest.id,
        )
    };
    (title, detail)
}

fn append_section(out: &mut String, heading: &str, items: impl IntoIterator<Item = String>) {
    let lines: Vec<String> = items.into_iter().collect();
    if lines.is_empty() {
        return;
    }
    out.push_str("\n\n");
    out.push_str(heading);
    out.push_str(":\n");
    out.push_str(&lines.join("\n"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use detached_core::plugins::{Exposure, FileHandler, Manifest, Mcp, State};

    #[test]
    fn consent_for_files_plugin_names_secrets_and_extensions() {
        let plugin = Plugin {
            scope: Scope::Global,
            dir: "/tmp/http".into(),
            hash: String::new(),
            state: State::Consent,
            shadowed: false,
            dev: false,
            from_catalog: false,
            has_source: false,
            git: None,
            settings: Default::default(),
            skills: vec![],
            playbooks: vec![],
            manifest: Manifest {
                detached: 3,
                id: "http".into(),
                name: "HTTP".into(),
                files: vec![FileHandler {
                    extensions: vec!["http".into(), "rest".into()],
                    names: vec![],
                    run: None,
                    private: Some("Requests".into()),
                }],
                mcp: Some(Mcp {
                    run: vec!["detached-http".into()],
                    prefix: None,
                    tools: None,
                    always_confirm: vec![],
                    exposure: Exposure::Direct,
                    binary: Default::default(),
                }),
                ..Default::default()
            },
        };
        let (_, detail) = prompt(&plugin, true);
        assert!(detail.contains("Sends requests with your secrets to addresses you allow"));
        assert!(detail.contains("Reads .http, .rest files you open"));
    }
}
