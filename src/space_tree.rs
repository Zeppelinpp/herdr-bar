//! Group switcher rows by Space, with linked worktrees under their primary Space.

use crate::items::{Item, KIND_SPACE};
use crate::pyjson::Value;
use crate::render::{Row, Tree};
use std::collections::{BTreeMap, HashMap};

pub type WorktreeParents = HashMap<String, String>;

/// Herdr's sidebar groups by repository identity, regardless of where the
/// checkout lives. A linked worktree with no open primary Space stands alone.
pub fn worktree_parents(workspaces: &[Value]) -> WorktreeParents {
    fn repo_key(space: &Value) -> Option<&str> {
        space
            .get("worktree")
            .get("repo_key")
            .as_str()
            .filter(|key| !key.is_empty())
    }
    let mut primary_by_repo = HashMap::new();
    for space in workspaces {
        if let Some((key, id)) = repo_key(space).zip(space.get("workspace_id").as_str()) {
            if space.get("worktree").get("is_linked_worktree").is_false() && !id.is_empty() {
                primary_by_repo.entry(key).or_insert(id);
            }
        }
    }
    workspaces
        .iter()
        .filter_map(|space| {
            if !space.get("worktree").get("is_linked_worktree").is_true() {
                return None;
            }
            let id = space
                .get("workspace_id")
                .as_str()
                .filter(|id| !id.is_empty())?;
            let parent = primary_by_repo.get(repo_key(space)?)?;
            Some((id.to_owned(), (*parent).to_owned()))
        })
        .collect()
}

#[derive(Default)]
struct SpaceGroup {
    entries: Vec<Row>,
    worktrees: Vec<(usize, Vec<Row>)>,
}

/// Input rows are in search or recency order. With no search, Space and
/// worktree headers follow the snapshot order. Within a Space, keep tab order.
pub fn group_rows(
    rows: Vec<Row>,
    items: &[Item],
    parents: &WorktreeParents,
    searching: bool,
) -> (Vec<Row>, usize) {
    let headings: HashMap<&str, usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.kind == KIND_SPACE)
        .map(|(index, item)| (item.workspace_id.as_str(), index))
        .collect();
    let mut root_order = Vec::new();
    let mut groups = HashMap::new();
    let mut loose = Vec::new();
    for row in rows {
        let workspace = items[row.item].workspace_id.as_str();
        let Some(&heading) = headings.get(workspace) else {
            loose.push(row);
            continue;
        };
        let root = parents
            .get(workspace)
            .and_then(|id| headings.get(id.as_str()))
            .copied()
            .unwrap_or(heading);
        let group = groups.entry(root).or_insert_with(|| {
            root_order.push(root);
            SpaceGroup::default()
        });
        if heading == root {
            group.entries.push(row);
        } else if let Some((_, entries)) = group
            .worktrees
            .iter_mut()
            .find(|(index, _)| *index == heading)
        {
            entries.push(row);
        } else {
            group.worktrees.push((heading, vec![row]));
        }
    }
    if !searching {
        root_order.sort_unstable();
    }

    let mut output = Vec::new();
    let mut heading_count = 0;
    for root in root_order {
        let mut group = groups.remove(&root).expect("each root has a group");
        output.push(heading_row(root, Tree::SpaceHeader));
        heading_count += 1;
        let has_worktrees = !group.worktrees.is_empty();
        append_entries(&mut output, group.entries, items, |last| {
            if last && !has_worktrees {
                Tree::Last
            } else {
                Tree::Branch
            }
        });
        if !searching {
            group
                .worktrees
                .sort_unstable_by_key(|(heading, _)| *heading);
        }
        let count = group.worktrees.len();
        for (index, (heading, entries)) in group.worktrees.into_iter().enumerate() {
            let last_worktree = index + 1 == count;
            output.push(heading_row(
                heading,
                Tree::WorktreeHeader {
                    last: last_worktree,
                },
            ));
            heading_count += 1;
            append_entries(&mut output, entries, items, |last| Tree::WorktreeEntry {
                last_worktree,
                last,
            });
        }
    }
    output.extend(loose);
    (output, heading_count)
}

fn heading_row(item: usize, tree: Tree) -> Row {
    Row {
        item,
        positions: Vec::new(),
        field_positions: BTreeMap::new(),
        tree,
    }
}

fn append_entries(
    output: &mut Vec<Row>,
    mut entries: Vec<Row>,
    items: &[Item],
    tree: impl Fn(bool) -> Tree,
) {
    entries.sort_unstable_by_key(|row| (items[row.item].tab_number.unwrap_or(i128::MAX), row.item));
    let count = entries.len();
    for (index, mut row) in entries.into_iter().enumerate() {
        row.tree = tree(index + 1 == count);
        output.push(row);
    }
}
