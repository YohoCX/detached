//! What the app tells an agent by itself: a chat shows one quiet line in its place.

use super::{CONTINUE, CONTINUE_ASSEMBLY, Item, fresh, plan, worker_asks};
use crate::inbox::WAKE;

const LINES: [(&str, &str); 3] = [
    (CONTINUE, "Went on from where it stopped"),
    (
        CONTINUE_ASSEMBLY,
        "The setup is approved, the agent went on",
    ),
    (WAKE, WOKEN),
];
const WOKEN: &str = "Woken by new messages";
/// How the news a prompt takes along begin; an agent's log has them in one text with it.
const NEWS: [&str; 4] = [
    plan::NEWS,
    plan::UNNAMED,
    fresh::GOES_ON,
    worker_asks::WAITS,
];

/// A prompt without the news it took along.
pub(super) fn without_news(prompt: &str) -> &str {
    let news = NEWS.iter().filter_map(|n| prompt.find(n)).min();
    &prompt[..news.unwrap_or(prompt.len())]
}

fn line(text: &str) -> Option<&'static str> {
    let told = without_news(text).trim_end();
    let found = LINES.iter().find(|(own, _)| *own == told);
    found.map(|(_, line)| *line)
}

impl Item {
    /// The line in place of a text that the app sent by itself.
    pub fn own_line(&self) -> Option<&'static str> {
        match self {
            Item::User(text) => line(text),
            Item::Woken => Some(WOKEN),
            _ => None,
        }
    }

    /// Begins a turn of the person. Words and the files after them are one turn.
    pub fn is_user_turn(&self) -> bool {
        matches!(self, Item::User(_) | Item::Attached(_))
    }

    /// What the person wrote.
    pub fn asked(&self) -> Option<&str> {
        match self {
            Item::User(text) if self.own_line().is_none() => Some(text),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use detached_core::backend::Update;

    use super::*;
    use crate::session::events::record;
    use crate::session::messages;

    #[test]
    fn an_agents_log_shows_what_the_app_sent_as_a_line() {
        let news = format!("{CONTINUE}{}\n- The owner added a task: Docs", plan::NEWS);
        for sent in [CONTINUE, CONTINUE_ASSEMBLY, WAKE, &news] {
            let read = messages(vec![Update::User(sent.into()), Update::Break]);
            assert!(read[0].own_line().is_some(), "{sent}");
            assert_eq!(read[0].asked(), None);
        }
    }

    #[test]
    fn a_log_gives_a_persons_message_back_without_the_news_it_took_along() {
        for news in NEWS {
            let sent = Update::User(format!("Go on{news}\n- More{}", NEWS[0]));
            assert_eq!(messages(vec![sent.clone()]), [Item::User("Go on".into())]);
            let mut items = vec![];
            record(&mut items, &mut 0, &mut Default::default(), sent);
            assert_eq!(items, [Item::User("Go on".into())]);
        }
    }

    #[test]
    fn what_a_person_wrote_stays_their_message() {
        for wrote in ["Go on", &format!("{CONTINUE}\n\nThen fix the test.")] {
            let item = Item::User(wrote.into());
            assert_eq!((item.own_line(), item.asked()), (None, Some(wrote)));
        }
    }
}
