//! A round as a document.

use detached_core::council::record::{Of, Subject};

use super::head::issue_title;
use super::*;

fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn title_of(mode: &str, subject: &Subject) -> SharedString {
    let mode = mode_name(mode);
    match &subject.of {
        Of::Branch => format!("{mode} · {}", subject.branch).into(),
        Of::Mr {
            number,
            head_ref,
            url,
            ..
        } => {
            let gitlab =
                head_ref.starts_with("refs/merge-requests/") || url.contains("/merge_requests/");
            format!("{mode} · {}", kernel::forge::format_number(gitlab, *number)).into()
        }
        Of::Issue { number, .. } => format!("{mode} · #{number}").into(),
        Of::Document { path } => {
            let name = crate::util::base_name(path);
            match name.is_empty() {
                true => mode.into(),
                false => format!("{mode} · {name}").into(),
            }
        }
        Of::Question { text } => {
            let excerpt = crate::util::first_line(&flat(text));
            match excerpt.is_empty() {
                true => mode.into(),
                false => format!("{mode} · {excerpt}").into(),
            }
        }
    }
}

fn tip_subject(subject: &Subject) -> Option<String> {
    match &subject.of {
        Of::Branch | Of::Mr { .. } => (!subject.branch.is_empty()).then(|| subject.branch.clone()),
        Of::Issue { number, title, .. } => Some(issue_title(*number, title)),
        Of::Document { path } => (!path.is_empty()).then(|| path.clone()),
        Of::Question { text } => {
            let text = flat(text);
            (!text.is_empty()).then(|| crate::util::row_line(&text))
        }
    }
}

/// The round's record, live or read.
fn record<'a>(doc: &Doc, cx: &'a App) -> Option<&'a State> {
    let Doc::Council { repo, task, round } = doc else {
        return None;
    };
    if let Some(p) = live::find_in(Workspace::get(cx).scope().id(), cx, repo, task, round) {
        return Some(&p.read(cx).state);
    }
    let rounds = kernel::council::loaded_rounds(cx, repo)?;
    rounds.records.get(&(task.clone(), round.clone()))
}

pub(in crate::council) struct CouncilDocs;
impl DocKind for CouncilDocs {
    fn view(&self, doc: &mut Doc, read_only: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Council { repo, task, round } = doc else {
            unreachable!()
        };
        let (repo, task, round) = (repo.clone(), task.clone(), round.clone());
        cx.new(|cx| RunView::new(repo, task, round, read_only, cx))
            .into()
    }
    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::Council { repo, task, round } = doc else {
            unreachable!()
        };
        format!("doc.council.{repo}.{task}.{round}").into()
    }
    fn title(&self, doc: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        let Doc::Council { task, .. } = doc else {
            unreachable!()
        };
        let Some(started) = record(doc, cx).and_then(|s| s.started.as_ref()) else {
            return task.clone().into();
        };
        title_of(&started.mode, &started.subject)
    }
    fn tip(&self, doc: &Doc, cx: &App) -> Option<SharedString> {
        let Doc::Council { repo, task, round } = doc else {
            return None;
        };
        let state = record(doc, cx);
        let started = state.and_then(|s| s.started.as_ref());
        let subject = started
            .and_then(|s| tip_subject(&s.subject))
            .unwrap_or_else(|| task.clone());
        let at = state.map(|s| s.at).filter(|at| *at > 0);
        let parts = [
            Some(Workspace::get(cx).name_of(repo).to_owned()),
            Some(subject),
            Some(round.clone()),
            at.map(|at| crate::util::when(at / 1000)),
        ];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        Some(parts.join(" · ").into())
    }
    fn activated(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<RunView>() {
            v.update(cx, |v, cx| {
                v.mode = kernel::ui_state::get(MODE, cx).unwrap_or(FINDINGS);
                v.sync_selection(cx);
                cx.notify();
            });
        }
    }
    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<FocusHandle> {
        let v = view.clone().downcast::<RunView>().ok()?;
        let v = v.read(cx);
        v.shows_findings(cx).then(|| v.focus.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subject(branch: &str, of: Of) -> Subject {
        Subject {
            repo: "/r".into(),
            branch: branch.into(),
            remote: false,
            base: "main".into(),
            base_sha: String::new(),
            head_sha: String::new(),
            of,
        }
    }

    #[test]
    fn title_and_tip_cover_every_council_subject_kind() {
        let branch = subject("retry", Of::Branch);
        assert_eq!(title_of("review", &branch), "Review · retry");
        assert_eq!(tip_subject(&branch).as_deref(), Some("retry"));

        let mr = subject(
            "feat",
            Of::Mr {
                number: 7,
                title: "Retry".into(),
                author: "a".into(),
                url: "https://example.com/group/app/-/merge_requests/7".into(),
                remote: "origin".into(),
                head_ref: "refs/merge-requests/7/head".into(),
                fork: false,
            },
        );
        assert_eq!(title_of("review", &mr), "Review · !7");
        assert_eq!(tip_subject(&mr).as_deref(), Some("feat"));

        let issue = subject(
            "",
            Of::Issue {
                number: 42,
                title: "  Retry hangs  ".into(),
                author: "a".into(),
                url: String::new(),
            },
        );
        assert_eq!(title_of("triage", &issue), "Triage · #42");
        assert_eq!(tip_subject(&issue).as_deref(), Some("#42 Retry hangs"));

        let doc = subject(
            "",
            Of::Document {
                path: "docs/PLAN.md".into(),
            },
        );
        assert_eq!(title_of("plan-review", &doc), "Plan review · PLAN.md");
        assert_eq!(tip_subject(&doc).as_deref(), Some("docs/PLAN.md"));

        let q = subject(
            "",
            Of::Question {
                text: "  How far does\n  retry back off in practice? ".into(),
            },
        );
        assert_eq!(
            title_of("dialectic", &q),
            "Dialectic · How far does retry back…"
        );
        assert_eq!(
            tip_subject(&q).as_deref(),
            Some("How far does retry back off in practice?")
        );

        let empty_q = subject("", Of::Question { text: "   ".into() });
        assert_eq!(title_of("brainstorm", &empty_q), "Brainstorm");
        assert_eq!(tip_subject(&empty_q), None);
    }
}
