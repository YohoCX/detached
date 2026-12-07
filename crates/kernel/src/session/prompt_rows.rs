use std::collections::BTreeMap;

pub(crate) type PromptRows = BTreeMap<usize, String>;

pub(crate) fn splice(rows: &mut PromptRows, at: usize, removed: usize, added: usize) {
    let tail = rows.split_off(&at);
    rows.extend(
        tail.into_iter()
            .filter(|(i, _)| *i >= at + removed)
            .map(|(i, receipt)| (i - removed + added, receipt)),
    );
}

pub(crate) fn first(rows: &PromptRows, receipt: &str, text_and_files: bool) -> Option<usize> {
    let (last, _) = rows.iter().rev().find(|(_, id)| *id == receipt)?;
    last.checked_sub(usize::from(text_and_files))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trimming_replay_and_inserting_changes_keep_receipts_on_their_items() {
        let mut rows =
            PromptRows::from([(0, "old".into()), (3, "first".into()), (6, "second".into())]);
        splice(&mut rows, 0, 2, 1);
        splice(&mut rows, 4, 0, 2);
        assert_eq!(first(&rows, "old", false), None);
        assert_eq!(first(&rows, "first", false), Some(2));
        assert_eq!(first(&rows, "second", true), Some(6));
    }

    #[test]
    fn retracting_text_and_attachments_removes_only_the_matching_receipt() {
        let mut rows = PromptRows::from([
            (1, "first".into()),
            (3, "returned".into()),
            (4, "next".into()),
        ]);
        let at = first(&rows, "returned", true).unwrap();
        splice(&mut rows, at, 2, 0);
        assert_eq!(
            rows,
            PromptRows::from([(1, "first".into()), (2, "next".into())])
        );
    }
}
