use std::collections::BTreeSet;
use std::process::Command;

use serde::Deserialize;

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    kind: Option<String>,
}

#[test]
fn workspace_dependencies_follow_the_crate_layers() {
    let output = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version=1", "--no-deps", "--offline"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let graph: Metadata = serde_json::from_slice(&output.stdout).unwrap();
    let names: BTreeSet<_> = graph.packages.iter().map(|p| p.name.as_str()).collect();
    for package in &graph.packages {
        let allowed: &[&str] = match package.name.as_str() {
            "detached-app" => &[
                "detached-render",
                "detached-ui",
                "detached-kit",
                "detached-kernel",
                "detached-core",
                "detached-remote",
            ],
            "detached-cli" => &["detached-core"],
            "detached-render" => &["detached-kit"],
            "detached-ui" => &["detached-kit"],
            "detached-kit" => &[],
            "detached-kernel" => &["detached-core", "detached-acp"],
            "detached-acp" => &["detached-core"],
            "detached-remote" => &["detached-server"],
            "detached-core"
            | "detached-server"
            | "detached-fakes"
            | "detached-forge-fake"
            | "detached-plugins-native" => &[],
            name => panic!("Declare the workspace layer for {name}"),
        };
        for dep in &package.dependencies {
            let target = dep.name.as_str();
            if names.contains(target) && !allowed.contains(&target) {
                let fixture = dep.kind.as_deref() == Some("dev")
                    && (target == package.name
                        || (target == "detached-forge-fake"
                            && matches!(
                                package.name.as_str(),
                                "detached-app" | "detached-kernel" | "detached-core"
                            )));
                assert!(
                    fixture,
                    "{} cannot depend on {target} ({:?})",
                    package.name, dep.kind
                );
            }
        }
    }
}
