//! Matching for lists (actions, branches, missions, issues); files are ranked in core.

/// How far off the next word may be that a letter begins: `flog` finds `feature/PROJ-123-login`.
const NEAR: usize = 3;

pub struct Hit<'a, T> {
    pub item: &'a T,
    /// Char indices of the matched characters in the item's text.
    pub indices: Vec<usize>,
}

struct Letter {
    lower: char,
    /// It begins a word, a capital inside one too; a sign between words stands as one of its own.
    begins: bool,
    word: usize,
}

fn letters(text: &str) -> Vec<Letter> {
    let (mut word, mut before) = (0, ' ');
    let letter = |c: char| {
        let sign = !c.is_alphanumeric();
        let hump = c.is_uppercase() && before.is_lowercase();
        let begins = sign || hump || !before.is_alphanumeric();
        word += usize::from(begins && !sign);
        before = c;
        Letter {
            lower: c.to_lowercase().next().unwrap_or(c),
            begins,
            word: word + usize::from(sign),
        }
    };
    text.chars().map(letter).collect()
}

/// `want` as it stands in the text, `gtf` at the beginnings of the words of `Go to File`, or `brch`
/// in one word of `new-branch`.
fn place(want: &[char], text: &[Letter]) -> Option<Vec<usize>> {
    let whole = |run: &[Letter]| run.iter().map(|l| l.lower).eq(want.iter().copied());
    if let Some(at) = text.windows(want.len()).position(whole) {
        return Some((at..at + want.len()).collect());
    }
    beginnings(want, text).or_else(|| in_a_word(want, text))
}

fn beginnings(want: &[char], text: &[Letter]) -> Option<Vec<usize>> {
    // For each letter wanted, the last way to come to it.
    let mut ways: Vec<Option<Vec<usize>>> = vec![None; want.len()];
    for (i, letter) in text.iter().enumerate() {
        for n in (0..want.len()).rev().filter(|n| want[*n] == letter.lower) {
            let near = |way: &Vec<usize>| {
                let last = way[way.len() - 1];
                last + 1 == i || letter.begins && letter.word - text[last].word <= NEAR
            };
            let way = match n {
                0 => letter.begins.then(Vec::new),
                _ => ways[n - 1].clone().filter(near),
            };
            if let Some(mut way) = way {
                way.push(i);
                ways[n] = Some(way);
            }
        }
    }
    ways.pop()?
}

fn in_a_word(want: &[char], text: &[Letter]) -> Option<Vec<usize>> {
    let starts = (0..text.len()).filter(|i| text[*i].begins && text[*i].lower == want[0]);
    starts.into_iter().find_map(|start| {
        let mut found = vec![];
        let word = text.iter().enumerate().skip(start);
        for (i, letter) in word.take_while(|(_, l)| l.word == text[start].word) {
            if want.get(found.len()) == Some(&letter.lower) {
                found.push(i);
            }
        }
        (found.len() == want.len()).then_some(found)
    })
}

/// Where the words of `query` stand in `text`, in any order and any case; None when one does not.
pub fn find(query: &str, text: &str) -> Option<Vec<usize>> {
    let text = letters(text);
    let mut found = vec![];
    for word in query.split_whitespace() {
        let want: Vec<_> = word.chars().flat_map(char::to_lowercase).collect();
        found.extend(place(&want, &text)?);
    }
    found.sort_unstable();
    found.dedup();
    Some(found)
}

/// Whether each word of `query` stands in one of `texts`, for a list that keeps its own order.
pub fn among(query: &str, texts: &[&str]) -> bool {
    let mut words = query.split_whitespace();
    words.all(|word| texts.iter().any(|text| find(word, text).is_some()))
}

/// Tighter and earlier matches score higher.
fn score(indices: &[usize]) -> f64 {
    match (indices.first(), indices.last()) {
        (Some(&first), Some(&last)) => first as f64 - last as f64 - first as f64 / 100.0,
        _ => 0.0,
    }
}

/// Matching items, best first; an empty query keeps them all in order.
pub fn filter<'a, T>(items: &'a [T], query: &str, text: impl Fn(&T) -> &str) -> Vec<Hit<'a, T>> {
    let hit = |item| find(query, text(item)).map(|indices| Hit { item, indices });
    let mut out: Vec<_> = items.iter().filter_map(hit).collect();
    out.sort_by(|a, b| score(&b.indices).total_cmp(&score(&a.indices)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_stand_together_begin_words_or_are_in_one() {
        assert_eq!(find("GTF", "Go to File").unwrap(), [0, 3, 6]);
        assert_eq!(find("gin", "login").unwrap(), [2, 3, 4]);
        assert_eq!(find("filetr", "src/FileTree").unwrap(), [4, 5, 6, 7, 8, 9]);
        assert_eq!(
            find("feat/lo", "feature/login").unwrap(),
            [0, 1, 2, 3, 7, 8, 9]
        );
        assert_eq!(find("brch", "new-branch").unwrap(), [4, 5, 8, 9]);
        assert!(find("flog", "feature/PROJ-123-login").is_some());
        assert!(find("appchanges", "crates/app/src/sessions/changes.rs").is_some());
        assert_eq!(find("log", "flow of a log").unwrap(), [10, 11, 12]);
        assert_eq!(find("", "anything"), Some(vec![]));
        assert_eq!(find("xyz", "Go to File"), None);
    }

    #[test]
    fn letters_spread_over_a_sentence_find_nothing() {
        let title = "The login page loses what was typed";
        assert_eq!(find("test", title), None);
        assert_eq!(find("tpt", title), None);
        assert!(find("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaab", &"a ".repeat(200)).is_none());
    }

    #[test]
    fn words_stand_in_any_order_and_in_any_of_the_texts() {
        assert!(find("page log", "The login page").is_some());
        assert!(find("page board", "The login page").is_none());
        assert!(among("api log", &["shop/api", "Fix login"]));
        assert!(!among("api main", &["shop/api", "Fix login"]));
        assert!(among("", &[]));
    }

    #[test]
    fn ranks_tighter_matches_first_and_keeps_order_for_an_empty_query() {
        let items = ["feature/login", "fix-logging", "main"];
        let names = |q| {
            filter(&items, q, |s| s)
                .iter()
                .map(|h| *h.item)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("log"), ["fix-logging", "feature/login"]);
        assert_eq!(names(""), items);
        assert_eq!(*filter(&["a-x-b-c", "abc"], "abc", |s| s)[0].item, "abc");
    }
}
