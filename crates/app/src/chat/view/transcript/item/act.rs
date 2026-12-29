use detached_core::host::Act;
use gpui_kit::App;

pub(super) fn act_text(act: &Act, cx: &App) -> String {
    match act {
        Act::Proc(p) => format!(
            "{:?} the process {} in {}",
            p.op,
            p.name,
            p.repo.as_deref().unwrap_or_default()
        ),
        Act::Define(d) => format!(
            "Defined the process {} in {}",
            d.name,
            d.repo.as_deref().unwrap_or_default()
        ),
        Act::Env(e) => e.says(e.repo.as_deref().unwrap_or("this workspace")),
        Act::Gate(g) => format!("Checked {}", g.repo.as_deref().unwrap_or_default()),
        Act::Work(work) => {
            format!(
                "Started a worker in {}",
                work.repo.as_deref().unwrap_or_default()
            )
        }
        Act::Gone(args) => match args["branch"].as_str() {
            Some(branch) => format!("Started a plan on {branch}"),
            None => "An action of an older version".into(),
        },
        Act::Track(edit) => (edit.summary()).unwrap_or_else(|| "Updated the task list".into()),
        Act::Name(n) => format!("Named the mission {}", n.name),
        Act::Title(t) => format!("Titled the chat {}", t.title),
        Act::Jira(j) | Act::Tracker(j) => match j {
            detached_core::host::JiraAct::Transition { key, to, .. } => {
                format!("Moved {key} to {to}")
            }
            detached_core::host::JiraAct::Comment { key, .. } => {
                format!("Commented on {key}")
            }
            detached_core::host::JiraAct::Assign { key, assignee, .. } => match assignee {
                detached_core::jira::Assignee::Me => format!("Assigned {key} to me"),
                detached_core::jira::Assignee::None => format!("Unassigned {key}"),
            },
            detached_core::host::JiraAct::Create {
                project,
                issue_type,
                summary,
                ..
            } => format!("Created {issue_type} in {project}: {summary}"),
        },
        Act::ReportStep(report) => {
            format!("Reported step at {}\n{}", report.sha, report.summary)
        }
        Act::AskLead(ask) => format!("Asked the lead: {}", ask.question),
        Act::Send(m) => format!("To {}: {}", crate::chat::name_of(&m.to, cx), m.text),
        Act::Watch(w) => {
            if let Some(id) = &w.stop {
                format!("Stopped watch {id}")
            } else if let Some(p) = &w.process {
                format!(
                    "Watching the process {p} in {}",
                    w.repo.as_deref().unwrap_or_default()
                )
            } else {
                format!(
                    "Watching the pipeline in {}",
                    w.repo.as_deref().unwrap_or_default()
                )
            }
        }
        Act::Forge(f) => {
            let target = if let Some(mr) = f.mr {
                format!(" MR #{mr}")
            } else if let Some(issue) = f.issue {
                format!(" issue #{issue}")
            } else if let Some(job) = f.job {
                format!(" job #{job}")
            } else if let Some(pipeline) = f.pipeline {
                format!(" pipeline #{pipeline}")
            } else {
                String::new()
            };
            format!(
                "Forge {}{target} in {}",
                f.op.as_str(),
                f.repo.as_deref().unwrap_or_default()
            )
        }
        act => format!("{act:?}"),
    }
}
