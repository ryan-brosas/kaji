//! Standalone projection fixture. Bytes make the example reproducible without a tokenizer.
#![forbid(unsafe_code)]
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq)]
enum Audience {
    Private(&'static str),
    Team(&'static str),
}

#[derive(Clone)]
struct Evidence {
    id: u32,
    project: &'static str,
    audience: Audience,
    patch: u32,
    rank: u8,
    text: String,
}

struct Request {
    actor: &'static str,
    team: Option<&'static str>,
    project: &'static str,
    patch: u32,
    selected: BTreeSet<u32>,
    limit: usize,
}

impl Request {
    fn visible(&self, item: &Evidence) -> bool {
        item.project == self.project
            && item.patch == self.patch
            && match item.audience {
                Audience::Private(owner) => self.actor == owner,
                Audience::Team(team) => self.team == Some(team),
            }
    }

    fn expand<'a>(&self, store: &'a BTreeMap<u32, Evidence>, id: u32) -> Option<&'a str> {
        store
            .get(&id)
            .filter(|item| self.visible(item))
            .map(|item| item.text.as_str())
    }

    fn project(
        &self,
        pinned: &str,
        store: &BTreeMap<u32, Evidence>,
        refs: &[u32],
    ) -> Result<String, &'static str> {
        if pinned.len() > self.limit {
            return Err("required context exceeds budget");
        }
        let mut out = pinned.to_owned();
        let unique: BTreeSet<_> = refs.iter().copied().collect();
        let mut items: Vec<_> = unique
            .intersection(&self.selected)
            .filter_map(|id| store.get(id))
            .filter(|row| self.visible(row))
            .collect();
        items.sort_by_key(|row| (std::cmp::Reverse(row.rank), row.id));
        for row in items {
            let block = format!("\n[{}] {}", row.id, row.text);
            if block.len() <= self.limit - out.len() {
                out.push_str(&block);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> Request {
        Request {
            actor: "builder",
            team: Some("cli"),
            project: "kaji",
            patch: 2,
            selected: BTreeSet::from([1, 2, 3, 4, 5]),
            limit: 80,
        }
    }
    fn row(id: u32, text: &str) -> Evidence {
        Evidence {
            id,
            project: "kaji",
            audience: Audience::Team("cli"),
            patch: 2,
            rank: 1,
            text: text.into(),
        }
    }
    const GOAL: &str = "Fix timeout. Do not apply.";
    #[test]
    fn team_growth_does_not_expand_the_selected_context() {
        let q = request();
        let mut store = BTreeMap::from([(1, row(1, "Retry after ack"))]);
        let before = q.project(GOAL, &store, &[1]).unwrap();
        for id in 6..1006 {
            store.insert(id, row(id, "Unrelated team update"));
        }
        let refs = store.keys().copied().collect::<Vec<_>>();
        assert_eq!(before, q.project(GOAL, &store, &refs).unwrap());
        assert!(before.contains("Retry after ack"));
    }
    #[test]
    fn access_and_revision_checked_before_render_and_again_on_expand() {
        let mut q = request();
        let mut store = BTreeMap::from([(1, row(1, "current"))]);
        store.insert(
            2,
            Evidence {
                audience: Audience::Private("lead"),
                ..row(2, "private")
            },
        );
        store.insert(
            3,
            Evidence {
                patch: 1,
                ..row(3, "stale pass")
            },
        );
        store.insert(
            4,
            Evidence {
                project: "other",
                ..row(4, "cross project")
            },
        );
        store.insert(
            5,
            Evidence {
                audience: Audience::Team("ops"),
                ..row(5, "other team")
            },
        );
        assert_eq!(
            q.project(GOAL, &store, &[1, 2, 3, 4, 5]).unwrap(),
            format!("{GOAL}\n[1] current")
        );
        assert_eq!(q.expand(&store, 1), Some("current"));
        q.team = None;
        assert_eq!(q.expand(&store, 1), None);
        assert_eq!(q.project(GOAL, &store, &[1]).unwrap(), GOAL);
    }
    #[test]
    fn duplicate_delivery_and_order_cannot_change_output() {
        let store = BTreeMap::from([
            (1, row(1, "one")),
            (2, row(2, "two")),
            (
                3,
                Evidence {
                    rank: 2,
                    ..row(3, "three")
                },
            ),
        ]);
        for refs in [&[2, 1, 3, 1][..], &[3, 2, 1][..]] {
            assert_eq!(
                request().project("", &store, refs).unwrap(),
                "\n[3] three\n[1] one\n[2] two"
            );
        }
    }
    #[test]
    fn over_budget_blocks_are_skipped_whole_and_required_text_is_never_cut() {
        let mut q = request();
        let store = BTreeMap::from([(1, row(1, &"x".repeat(1000))), (2, row(2, "✓"))]);
        let expected = format!("{GOAL}\n[2] ✓");
        q.limit = expected.len();
        assert_eq!(q.project(GOAL, &store, &[1, 2]).unwrap(), expected);
        q.limit -= 1;
        assert_eq!(q.project(GOAL, &store, &[1, 2]).unwrap(), GOAL);
        q.limit = GOAL.len() - 1;
        assert!(q.project(GOAL, &store, &[]).is_err());
    }
}
