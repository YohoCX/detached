pub(crate) struct Selection<K> {
    pub key: K,
    next: Option<K>,
    previous: Option<K>,
}

impl<K: Clone + PartialEq> Selection<K> {
    pub fn at(keys: &[K], at: usize) -> Option<Self> {
        Some(Self {
            key: keys.get(at)?.clone(),
            next: keys.get(at + 1).cloned(),
            previous: at.checked_sub(1).and_then(|i| keys.get(i)).cloned(),
        })
    }

    pub fn restore(&self, keys: &[K], at: usize) -> usize {
        std::iter::once(&self.key)
            .chain(self.next.iter())
            .chain(self.previous.iter())
            .find_map(|key| keys.iter().position(|k| k == key))
            .unwrap_or_else(|| at.min(keys.len().saturating_sub(1)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Open,
    Archive,
    Delete,
    End,
    Back,
    ConfirmDelete,
    Rename,
}

impl Command {
    pub fn choices(confirming: bool, editable: bool, renamable: bool, can_end: bool) -> Vec<Self> {
        if confirming {
            let mut commands = vec![Self::Back];
            if editable {
                commands.push(Self::ConfirmDelete);
            }
            return commands;
        }
        let mut commands = vec![Self::Open];
        if editable {
            commands.extend([Self::Archive, Self::Delete]);
        }
        if can_end {
            commands.push(Self::End);
        }
        if renamable {
            commands.push(Self::Rename);
        }
        commands.push(Self::Back);
        commands
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_to_the_same_conversation_or_its_neighbour_after_a_refresh() {
        let keys = ["a", "b", "c", "d"];
        let selection = Selection::at(&keys, 2).unwrap();
        for (keys, expected) in [
            (vec!["c", "a", "d"], 0),
            (vec!["new", "d", "a", "b"], 1),
            (vec!["b", "a"], 0),
            (vec!["another"], 0),
            (vec![], 0),
        ] {
            assert_eq!(selection.restore(&keys, 2), expected);
        }
        assert!(Selection::<&str>::at(&[], 0).is_none());
    }

    #[test]
    fn only_an_editable_conversation_can_advance_from_delete_to_confirmation() {
        use Command::*;
        assert_eq!(
            Command::choices(false, true, true, false),
            [Open, Archive, Delete, Rename, Back]
        );
        assert_eq!(
            Command::choices(false, true, true, true),
            [Open, Archive, Delete, End, Rename, Back]
        );
        assert_eq!(
            Command::choices(false, false, true, true),
            [Open, End, Rename, Back]
        );
        assert_eq!(Command::choices(false, false, false, false), [Open, Back]);
        assert_eq!(
            Command::choices(true, true, true, false),
            [Back, ConfirmDelete]
        );
        assert_eq!(Command::choices(true, false, false, false), [Back]);
    }
}
