//! Answers to what waits, from any place that shows it.

use std::collections::BTreeMap;

use detached_core::backend::{Question, Tool};
use gpui_kit::App;
use kernel::calls::{FixAction, Scope};
use kernel::session::{Answer, Item, Session};
use kernel::waiting::{Entry, Kind, Waiting};
use kernel::workspace::Workspace;

use crate::chat;

pub(crate) fn ask_item<'a>(
    session: &'a Session,
    id: &str,
) -> Option<(&'a Tool, Option<&'a str>, &'a [Question])> {
    session.items.iter().rev().find_map(|item| match item {
        Item::Ask {
            id: ask_id,
            tool,
            answer: Answer::Waiting,
            always,
            questions,
            ..
        } if id == ask_id => Some((tool, always.as_deref(), questions.as_slice())),
        _ => None,
    })
}

pub(crate) fn single_choice(questions: &[Question]) -> Option<&Question> {
    let [q] = questions else { return None };
    (!q.multi && !q.options.is_empty()).then_some(q)
}

pub(crate) fn answer_question(entry: &Entry, choice: &str, cx: &mut App) -> bool {
    let Kind::Ask { id, session, .. } = &entry.kind else {
        return false;
    };
    let Some(session) = session.upgrade() else {
        return false;
    };
    let Some(q) =
        ask_item(session.read(cx), id).and_then(|(_, _, questions)| single_choice(questions))
    else {
        return false;
    };
    let answers = BTreeMap::from([(q.question.clone(), choice.to_owned())]);
    answer_questions(entry, answers, cx)
}

pub(crate) fn answer_questions(
    entry: &Entry,
    answers: BTreeMap<String, String>,
    cx: &mut App,
) -> bool {
    let Kind::Ask { id, session, .. } = &entry.kind else {
        return false;
    };
    let Some(session) = session.upgrade() else {
        return false;
    };
    if session.read(cx).is_mirror() {
        chat::answer(
            &session,
            id.clone(),
            kernel::calls::AskAnswer::Questions(answers),
            cx,
        );
        return false;
    }
    let result = session.update(cx, |s, cx| s.answer_questions(id, answers, cx));
    report_result(result, None, cx)
}

pub(crate) fn answer(entry: &Entry, answer: Answer, cx: &mut App) -> bool {
    let Kind::Ask { id, session, .. } = &entry.kind else {
        return false;
    };
    let Some(session) = session.upgrade() else {
        return false;
    };
    let run = session.read(cx);
    let Some((tool, rule, _)) = ask_item(run, id) else {
        return false;
    };
    if council_blocked(tool) && answer != Answer::Rejected {
        return false;
    }
    if answer == Answer::Always && rule.or_else(|| run.ask_rule(id)).is_none() {
        return false;
    }
    if run.is_mirror() {
        chat::answer(
            &session,
            id.clone(),
            kernel::calls::AskAnswer::Permission(answer),
            cx,
        );
        return false;
    }
    let save_council =
        answer == Answer::Always && tool.kind.as_deref() == Some(kernel::council::launch::KIND);
    let result = session.update(cx, |s, cx| s.answer(id, answer, cx));
    let answered = report_result(result, None, cx);
    if answered && save_council {
        kernel::agents::set_council(cx, detached_core::adapters::CouncilStart::Free).detach();
    }
    answered
}

pub(crate) fn council_blocked(tool: &Tool) -> bool {
    tool.kind.as_deref() == Some(kernel::council::launch::KIND)
        && tool.input.as_ref().and_then(|i| i["blocked"].as_bool()) == Some(true)
}

fn report_result(
    result: detached_core::error::Result<()>,
    success: Option<&str>,
    cx: &mut App,
) -> bool {
    match result {
        Ok(()) => {
            if let Some(message) = success {
                kernel::activity::say(message, false, cx);
            }
            true
        }
        Err(e) => {
            kernel::activity::say(e.to_string(), true, cx);
            false
        }
    }
}

pub(crate) fn act_on_fix(entry: &Entry, merge: bool, cx: &mut App) {
    let Kind::Fix {
        task,
        round,
        finding,
        review,
        ..
    } = &entry.kind
    else {
        return;
    };
    let waiting = Waiting::get(cx);
    if !waiting.entries().any(|pending| pending == entry) || (merge && !review.mergeable) {
        return;
    }
    let scope = if let Some(scope) = &entry.scope {
        chat::route(scope, cx)
    } else {
        let places = waiting.places(&entry.repo);
        let local = Workspace::get(cx).local_id();
        places
            .iter()
            .find(|(ws, _)| ws == &local.workspace)
            .or_else(|| places.first())
            .map(|(ws, _)| Scope::local(ws.clone()))
    };
    let Some(scope) = scope.filter(Scope::is_connected) else {
        return;
    };
    let branch = review.branch.clone();
    let action = if merge {
        FixAction::Merge {
            branch,
            head: review.head.clone(),
            force: false,
        }
    } else {
        FixAction::Discard { branch }
    };
    let job = scope.fix_action(cx, [&*entry.repo, task, round, finding].into(), action);
    kernel::spawn(cx, async move |cx| {
        let result = job.await;
        cx.update(|cx| report_result(result, merge.then_some("Council fix merged"), cx));
    })
    .detach();
}
