//! A mission begun with its repositories: its chat is open while the worktrees are made.

use detached_core::sessions::Beginning;

use super::*;
use crate::calls::{ChatAction, ChatRef, OpenChat, Start, WriteOutcome};
use crate::chat::{self, Chat, State as ChatState};

fn begin(repos: Vec<String>, cx: &mut TestAppContext) -> (Entity<Chat>, ChatRef) {
    begin_as(None, repos, cx)
}

fn begin_as(
    receipt: Option<&str>,
    repos: Vec<String>,
    cx: &mut TestAppContext,
) -> (Entity<Chat>, ChatRef) {
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let start = Start {
        begin: Beginning {
            repos,
            branch: None,
            name: "say hello".into(),
            bases: Default::default(),
        },
        provider: CLAUDE.id.into(),
        model: None,
        effort: None,
        prompt: "say hello".into(),
        receipt: receipt.map(String::from),
    };
    let open = cx.read(|cx| scope.open_chat(cx, OpenChat::Start(Box::new(start))));
    let at = cx.foreground_executor().block_test(open).unwrap();
    let chat = cx.read(|cx| chat::by_id(scope.id(), &at.id, cx).unwrap());
    (chat, at)
}

fn said(chat: &Chat, cx: &App) -> Vec<String> {
    let feed = chat.feed(cx).filter_map(|(_, item)| match item {
        Item::User(text) | Item::Text(text) => Some(text.clone()),
        _ => None,
    });
    feed.collect()
}

#[gpui::test]
fn its_message_waits_for_the_worktrees_and_a_failed_try_goes_on(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let blocked = Path::new(&f.repo).join(".git/worktrees");
    std::fs::write(&blocked, "").unwrap();
    let (chat, at) = begin(vec![f.repo.clone()], cx);
    chat.read_with(cx, |c, cx| {
        let preparing = c.preparing().unwrap();
        assert_eq!(preparing.messages[0].text, "say hello");
        assert_eq!(preparing.repos.len(), 1);
        assert_eq!(c.state(cx), ChatState::Working);
    });
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Failed);
    let sent = chat.update(cx, |c, cx| c.send("say again", cx));
    assert!(sent && chat.read_with(cx, |c, _| c.sessions.is_empty()));

    std::fs::remove_file(&blocked).unwrap();
    let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
    let again = cx.read(|cx| scope.chat_action(cx, at.id.clone(), ChatAction::Prepare));
    let again = cx.foreground_executor().block_test(again);
    assert!(matches!(again, WriteOutcome::Confirmed(())));
    wait_until(cx, |cx| said(chat.read(cx), cx).len() == 4);
    chat.read_with(cx, |c, cx| {
        assert!(c.preparing().is_none());
        let said = said(c, cx);
        let said: Vec<_> = said.iter().filter_map(|s| s.lines().next()).collect();
        assert_eq!(said, ["say hello", "hello", "say again", "again"]);
        let sets = Workspace::get(cx).sessions();
        let set = sets.iter().find(|s| s.id == at.workset).unwrap();
        assert_eq!(set.name, "say hello");
        assert_eq!(set.members[0].branch.as_deref(), set.unnamed_branch());
    });
}

#[gpui::test]
fn without_repositories_the_message_goes_at_once(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let (chat, _) = begin(vec![], cx);
    assert!(chat.read_with(cx, |c, _| c.preparing().is_none()));
    wait_until(cx, |cx| said(chat.read(cx), cx) == ["say hello", "hello"]);
}

#[gpui::test]
fn work_that_is_sent_again_leads_to_the_mission_it_began(cx: &mut TestAppContext) {
    let f = boot_fake(cx, Fake::Claude);
    f.list(cx);
    let (chat, at) = begin_as(Some("first"), vec![f.repo.clone()], cx);
    let again = begin_as(Some("first"), vec![f.repo.clone()], cx);
    assert_eq!((&again.0, &again.1.workset), (&chat, &at.workset));
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    assert_eq!(begin_as(Some("first"), vec![f.repo.clone()], cx).0, chat);
    assert_ne!(begin_as(Some("second"), vec![f.repo.clone()], cx).0, chat);
}
