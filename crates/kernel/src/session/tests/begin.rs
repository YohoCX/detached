//! A mission begun with its repositories: its chat is open while the worktrees are made.

use detached_core::sessions::Beginning;

use super::*;
use crate::calls::{ChatAction, ChatRef, OpenChat, Start, WriteOutcome};
use crate::chat::{self, Chat, State as ChatState};

fn begin(repos: Vec<String>, cx: &mut TestAppContext) -> (Entity<Chat>, ChatRef) {
    let begun = asks(None, repos, cx);
    let at = cx.foreground_executor().block_test(begun).unwrap();
    let scope = ScopeId::local(at.workspace.clone());
    let chat = cx.read(|cx| chat::by_id(&scope, &at.id, cx).unwrap());
    (chat, at)
}

fn asks(
    receipt: Option<&str>,
    repos: Vec<String>,
    cx: &mut TestAppContext,
) -> Task<Result<ChatRef>> {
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
    cx.read(|cx| scope.open_chat(cx, OpenChat::Start(Box::new(start))))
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
    let asks = |receipt, cx: &mut TestAppContext| asks(Some(receipt), vec![f.repo.clone()], cx);
    // The second comes before the first has made its mission.
    let both = futures::future::join(asks("first", cx), asks("first", cx));
    let (at, again) = cx.foreground_executor().block_test(both);
    let (at, again) = (at.unwrap(), again.unwrap());
    assert_eq!((&again.id, &again.workset), (&at.id, &at.workset));
    let begun = |receipt, cx: &mut TestAppContext| {
        let begun = asks(receipt, cx);
        cx.foreground_executor().block_test(begun).unwrap().workset
    };
    assert_ne!(begun("second", cx), at.workset);

    let scope = ScopeId::local(at.workspace.clone());
    let chat = cx.read(|cx| chat::by_id(&scope, &at.id, cx).unwrap());
    wait_until(cx, |cx| chat.read(cx).state(cx) == ChatState::Done);
    cx.update(|cx| chat::close(&chat, cx));
    assert_eq!(begun("first", cx), at.workset);

    sessions::archive(&f.core, &at.workspace, &at.workset).unwrap();
    let new = begun("first", cx);
    assert_ne!(new, at.workset);
    assert_eq!(begun("first", cx), new);
}
