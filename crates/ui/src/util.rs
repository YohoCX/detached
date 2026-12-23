pub mod fuzzy {
    pub struct Hit<'a, T> {
        pub item: &'a T,
        /// Char indices of the matched characters in the item's text.
        pub indices: Vec<usize>,
    }

    /// Case-insensitive subsequence match; tighter and earlier matches score higher.
    fn score(query: &str, text: &str) -> Option<(f64, Vec<usize>)> {
        let q: Vec<char> = query
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect();
        let mut indices = vec![];
        for (i, c) in text.chars().enumerate() {
            match q.get(indices.len()) {
                Some(&want) if c.to_lowercase().next() == Some(want) => indices.push(i),
                None => break,
                _ => {}
            }
        }
        if indices.len() < q.len() {
            return None;
        }
        let (Some(&first), Some(&last)) = (indices.first(), indices.last()) else {
            return Some((0.0, indices));
        };
        Some((first as f64 - last as f64 - first as f64 / 100.0, indices))
    }

    /// Matching items, best first; an empty query keeps them all in order.
    pub fn filter<'a, T>(
        items: &'a [T],
        query: &str,
        text: impl Fn(&T) -> &str,
    ) -> Vec<Hit<'a, T>> {
        let mut out: Vec<_> = items
            .iter()
            .filter_map(|item| {
                score(query, text(item)).map(|(s, indices)| (s, Hit { item, indices }))
            })
            .collect();
        out.sort_by(|a, b| b.0.total_cmp(&a.0));
        out.into_iter().map(|(_, hit)| hit).collect()
    }

    /// `text` split into runs, each marked whether its chars are at `indices`.
    pub fn segments(text: &str, indices: &[usize]) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = vec![];
        for (i, c) in text.chars().enumerate() {
            let hit = indices.contains(&i);
            match out.last_mut() {
                Some((run, h)) if *h == hit => run.push(c),
                _ => out.push((c.to_string(), hit)),
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn matches_subsequences_case_insensitively() {
            assert_eq!(score("gtf", "Go to File").unwrap().1, [0, 3, 6]);
            assert!(score("xyz", "Go to File").is_none());
            assert_eq!(score("", "anything"), Some((0.0, vec![])));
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

        #[test]
        fn splits_text_into_highlight_runs() {
            assert_eq!(
                segments("main", &[0, 1]),
                [("ma".to_string(), true), ("in".to_string(), false)]
            );
        }
    }
}
