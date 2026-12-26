use std::path::Path;

use detached_core::git::testutil::Sandbox;
use serde_json::{Value, json};

use super::{deep, words, write};
use crate::common;

pub const LONG_MODEL: &str = "arn:aws:bedrock:eu-central-1:000000000000:application-inference-profile/claude-opus-5-for-the-platform-team";

/// The fake agent with many commands, models and skills; `show answer` says an answer with all that
/// Markdown has.
pub fn seed(sb: &Sandbox, repo: &Path) {
    let claude = common::claude(sb, &detached_core::testutil::claude::fake());
    let model = |value: &str, name: &str| {
        json!({"value": value, "resolvedModel": value, "displayName": name, "description": words(180),
            "supportedEffortLevels": ["low", "medium", "high", "xhigh", "max"], "supportsAutoMode": true})
    };
    let long = "Opus 5 with one million tokens of context, for long work on large code";
    let models = [
        model("default", "Default (recommended)"),
        model("opus", long),
        model("opus-fast", &format!("{long}, fast")),
        model("sonnet", "Sonnet"),
        model(LONG_MODEL, LONG_MODEL),
        model("haiku", "Haiku"),
    ];
    let spent = [
        ("Messages", 98_000),
        ("System prompt", 9_200),
        ("MCP tools of the international settlement server", 31_000),
        ("Skills", 13_000),
        ("Free space", 48_800),
    ];
    let spent = spent.map(|(name, tokens)| json!({"name": name, "tokens": tokens}));
    let fake = json!({
        "commands": (0..40).map(command).collect::<Vec<_>>(),
        "models": models,
        "context": {"totalTokens": 151_200, "maxTokens": 200_000, "categories": spent},
        "rate_limits": {
            "five_hour": {"utilization": 91.5, "resets_at": "2099-12-25T23:00:00Z"},
            "seven_day": {"utilization": 64.0, "resets_at": "2099-12-29T23:00:00Z"},
        },
    });
    write(&claude, "fake.json", fake.to_string());
    write(&claude, "answer", answer());
    let names = [
        "review-the-pull-request-against-the-list-of-rules",
        "docs",
        "reconcile-failed-attempts-with-the-provider-reports-of-the-month",
    ];
    for (at, n) in [
        (repo.join(".claude/skills"), 12),
        (claude.join("skills"), 6),
    ] {
        for i in 0..n {
            let about = words([300, 1500, 60][i % 3]);
            let text = format!("---\ndescription: {about}\n---\nDo it.\n");
            write(&at, &format!("{}-{i}/SKILL.md", names[i % 3]), text);
        }
    }
    write(repo, ".git/info/exclude", ".claude\n");
}

fn command(i: usize) -> Value {
    let names = [
        "review",
        "release-notes",
        "international-settlement:reconcile-failed-attempts-with-the-provider-reports",
        "docs",
        "team-conventions:check-every-changed-file-against-the-list-of-rules",
    ];
    let hint = "<pull request number or a branch name, or nothing for the current branch>";
    let hint = if i % 2 == 0 { "" } else { hint };
    let about = words([300, 1500, 40, 700, 0][i % 5]).replace(". ", ".\n\n");
    json!({"name": format!("{}-{i}", names[i % 5]), "description": about, "argumentHint": hint})
}

fn answer() -> String {
    let file = deep(0);
    let row = |i: usize| {
        let said = words(40 + i * 12);
        format!(
            "| Provider number {i} | Netherlands | 812 ms | 46 ms | {said} | `{file}` | tester | 2026-12-2{i} |\n"
        )
    };
    let rows: String = (0..9).map(row).collect();
    let line = "let attempts = repository.attempts(provider, merchant, currency, from, to).await?.into_iter().filter(|a| a.is_final()).collect::<Vec<_>>();";
    format!(
        "## What I found in the reconciliation of failed attempts with the settlement reports\n\n{}\n\n\
        | Provider | Country | Before | After | What the bank answered | File | Who looks at it | When |\n\
        | --- | --- | ---: | ---: | --- | --- | --- | --- |\n{rows}\n\
        ```rust\n{line}\n```\n\n1. First\n   - Nested one with `{file}`\n     - Nested two {}\n2. Second\n\n\
        https://example.com/{}\n\n> {}\n",
        words(300),
        words(200),
        "reports/international/settlement/".repeat(9),
        words(300),
    )
}
