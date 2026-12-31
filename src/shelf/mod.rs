//! The File shelf: files dropped on the island wait here until they are
//! dragged out again. Only where they are is kept (`data\shelf.json`); the
//! files themselves stay where they were.

pub mod drop;
pub mod panel;

use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

use crate::events::{AppEvent, EventSender};
use crate::log;
use crate::taskbar::icon_helper::icon_pixels_aside;
use crate::taskbar::icons::thumbnail_pixels;

pub const MOST: usize = 60;
/// The longest group name the shelf keeps.
pub const GROUP_NAME_MAX: usize = 40;
/// Pictures are kept at this size (px) and drawn smaller.
const PICTURE_PX: i32 = 112;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub path: String,
    /// It was dragged out: when it is gone, it was moved.
    #[serde(default)]
    pub out: bool,
    /// Its group; none is the implicit Ungrouped view.
    #[serde(default)]
    pub group: Option<u32>,
}

impl Item {
    pub fn name(&self) -> String {
        // A whole drive has no name of its own.
        Path::new(&self.path).file_name().map_or_else(|| self.path.clone(), |n| n.to_string_lossy().into_owned())
    }
}

/// A named group on the shelf. IDs stay stable when a group is renamed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: u32,
    pub name: String,
}

/// Which items a shelf view shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GroupView {
    #[default]
    All,
    Ungrouped,
    Group(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupError {
    Empty,
    TooLong,
    Duplicate,
    Missing,
}

/// What is kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shelf {
    pub items: Vec<Item>,
    /// Dragged out, files are moved as with cut and paste; otherwise they are
    /// copied, and stay here for the next place.
    pub moves: bool,
    /// Named groups. Older files have none and every item is Ungrouped.
    pub groups: Vec<Group>,
}

/// News from a drag over the island, and from the background.
#[derive(Debug)]
pub enum News {
    /// Files are over the island, at a point of the screen. `convert`: some
    /// of them can be converted.
    Over { x: i32, y: i32, convert: bool },
    Left,
    Dropped { files: Vec<String>, x: i32, y: i32, convert: bool },
    /// Those looked for, and whether they are still there.
    Looked(Vec<(String, bool)>),
    Picture { of: String, size: (u32, u32), pixels: Vec<u8> },
}

pub fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The list with `files` at its end, without doubles; false: not all fit.
pub fn with(list: &[Item], files: &[String]) -> (Vec<Item>, bool) {
    let mut out = list.to_vec();
    for f in files {
        // Dropped again: it is wanted again.
        if let Some(i) = out.iter_mut().find(|i| same(&i.path, f)) {
            i.out = false;
        } else if out.len() < MOST {
            out.push(Item { path: f.clone(), out: false, group: None });
        } else {
            return (out, false);
        }
    }
    (out, true)
}

fn group_name(name: &str) -> Result<&str, GroupError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(GroupError::Empty);
    }
    if name.chars().count() > GROUP_NAME_MAX {
        return Err(GroupError::TooLong);
    }
    Ok(name)
}

/// Adds a group with a fresh stable ID.
pub fn add_group(groups: &mut Vec<Group>, name: &str) -> Result<u32, GroupError> {
    let name = group_name(name)?;
    if groups.iter().any(|g| same(&g.name, name)) {
        return Err(GroupError::Duplicate);
    }
    let id = groups.iter().map(|g| g.id).max().unwrap_or(0).saturating_add(1);
    groups.push(Group { id, name: name.to_string() });
    Ok(id)
}

pub fn rename_group(groups: &mut [Group], id: u32, name: &str) -> Result<(), GroupError> {
    let name = group_name(name)?;
    let at = groups.iter().position(|g| g.id == id).ok_or(GroupError::Missing)?;
    if groups.iter().enumerate().any(|(i, g)| i != at && same(&g.name, name)) {
        return Err(GroupError::Duplicate);
    }
    groups[at].name = name.to_string();
    Ok(())
}

/// Deletes a group and moves its members back to Ungrouped.
pub fn delete_group(groups: &mut Vec<Group>, items: &mut [Item], id: u32) -> bool {
    let Some(at) = groups.iter().position(|g| g.id == id) else { return false };
    groups.remove(at);
    for item in items.iter_mut().filter(|i| i.group == Some(id)) {
        item.group = None;
    }
    true
}

fn known_group(groups: &[Group], id: u32) -> bool {
    groups.iter().any(|g| g.id == id)
}

/// Indices of items in a view, preserving their flat shelf order. Unknown
/// group IDs are treated as Ungrouped so damaged data stays reachable.
pub fn visible_indices(items: &[Item], groups: &[Group], view: GroupView) -> Vec<usize> {
    items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let shown = match view {
                GroupView::All => true,
                GroupView::Ungrouped => item.group.is_none_or(|id| !known_group(groups, id)),
                GroupView::Group(id) => item.group == Some(id) && known_group(groups, id),
            };
            shown.then_some(i)
        })
        .collect()
}

/// Moves `path` into `group`, before `before` when it is in that group, or at
/// the end of the group. Other items keep their order and paths never change.
pub fn move_item(items: &mut Vec<Item>, path: &str, group: Option<u32>, before: Option<&str>) -> bool {
    let Some(at) = items.iter().position(|i| same(&i.path, path)) else { return false };
    if items[at].group == group && before.is_some_and(|target| same(target, path)) {
        return true;
    }
    let mut item = items.remove(at);
    item.group = group;
    let before_at = before
        .filter(|b| !same(b, path))
        .and_then(|b| items.iter().position(|i| same(&i.path, b) && i.group == group));
    let at = before_at.unwrap_or_else(|| items.iter().rposition(|i| i.group == group).map_or(items.len(), |i| i + 1));
    items.insert(at, item);
    true
}

/// Those that were dragged out and aren't there any more were moved.
pub fn without_moved(list: &[Item], looked: &[(String, bool)]) -> Vec<Item> {
    let gone = |i: &Item| looked.iter().any(|(p, there)| !there && same(p, &i.path));
    list.iter().filter(|i| !(i.out && gone(i))).cloned().collect()
}

fn is_there(path: &str) -> bool {
    !matches!(std::fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound)
}

/// Looks in the background (after `wait`) whether files are still there, and
/// for pictures of those in `bare`.
fn look(all: Vec<String>, bare: Vec<String>, wait: Duration, tx: EventSender) {
    let spawned = std::thread::Builder::new().name("shelf".into()).spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        std::thread::sleep(wait);
        let looked = all.into_iter().map(|p| (is_there(&p), p)).map(|(there, p)| (p, there)).collect();
        tx.send(AppEvent::Shelf(News::Looked(looked)));
        for of in bare {
            match thumbnail_pixels(&of, PICTURE_PX).ok().or_else(|| icon_pixels_aside(&of, PICTURE_PX)) {
                Some((w, h, pixels)) => tx.send(AppEvent::Shelf(News::Picture { of, size: (w, h), pixels })),
                None => log::debug("shelf: no picture"),
            }
        }
    });
    if let Err(e) = spawned {
        log::debug(&format!("shelf thread failed: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn paths(l: &[Item]) -> Vec<&str> {
        l.iter().map(|i| i.path.as_str()).collect()
    }

    #[test]
    fn files_are_there_once_and_not_more_than_fit() {
        let (a, all) = with(&[], &s(&["D:/a.txt", "D:/b.txt", "d:/A.TXT"]));
        assert_eq!((paths(&a), all), (vec!["D:/a.txt", "D:/b.txt"], true));
        let many: Vec<String> = (0..MOST + 1).map(|i| format!("{i}")).collect();
        let (b, all) = with(&[], &many);
        assert_eq!((b.len(), all), (MOST, false));
        // One that is there already still counts as taken.
        assert!(with(&b, &s(&["3"])).1);
    }

    #[test]
    fn only_those_dragged_out_leave_when_they_are_gone() {
        let item = |p: &str, out| Item { path: p.into(), out, group: None };
        let list = [item("moved", true), item("copied", true), item("on a stick", false)];
        let looked = [("moved".to_string(), false), ("copied".into(), true), ("on a stick".into(), false)];
        assert_eq!(paths(&without_moved(&list, &looked)), ["copied", "on a stick"]);
        // Dropped on the shelf again before it was looked for.
        let (again, _) = with(&list, &s(&["moved"]));
        assert_eq!(without_moved(&again, &looked).len(), 3);
    }

    #[test]
    fn files_are_found_or_not() {
        assert!(is_there(&std::env::temp_dir().to_string_lossy()));
        assert!(!is_there(&kept_name()));
    }

    #[test]
    fn old_shelf_data_keeps_its_items_in_ungrouped() {
        let old: Shelf = serde_json::from_str(r#"{"items":[{"path":"D:/a.txt","out":true}],"moves":true}"#).unwrap();
        assert!(old.groups.is_empty());
        assert_eq!(old.items[0].group, None);
        assert!(old.moves && old.items[0].out);
        assert_eq!(visible_indices(&old.items, &old.groups, GroupView::All), [0]);
        assert_eq!(visible_indices(&old.items, &old.groups, GroupView::Ungrouped), [0]);
    }

    #[test]
    fn groups_can_be_added_renamed_and_deleted_without_losing_membership() {
        let mut groups = Vec::new();
        let a = add_group(&mut groups, "  Course ").unwrap();
        let b = add_group(&mut groups, "Intern").unwrap();
        assert_eq!(groups.iter().map(|g| (g.id, g.name.as_str())).collect::<Vec<_>>(), [(a, "Course"), (b, "Intern")]);
        assert_eq!(add_group(&mut groups, "course"), Err(GroupError::Duplicate));
        assert_eq!(add_group(&mut groups, " "), Err(GroupError::Empty));
        assert_eq!(add_group(&mut groups, &"x".repeat(GROUP_NAME_MAX + 1)), Err(GroupError::TooLong));
        rename_group(&mut groups, a, "Study").unwrap();
        assert_eq!(groups[0].name, "Study");
        assert_eq!(rename_group(&mut groups, 99, "Missing"), Err(GroupError::Missing));

        let mut items = vec![
            Item { path: "D:/report".into(), out: false, group: Some(a) },
            Item { path: "D:/other".into(), out: true, group: Some(b) },
        ];
        assert!(delete_group(&mut groups, &mut items, a));
        assert_eq!(groups.len(), 1);
        assert_eq!(items[0].group, None);
        assert_eq!(items[1].group, Some(b));
        assert!(!delete_group(&mut groups, &mut items, a));
    }

    #[test]
    fn views_filter_and_keep_flat_order_and_unknown_groups_stay_reachable() {
        let groups = vec![Group { id: 1, name: "A".into() }, Group { id: 2, name: "B".into() }];
        let item = |p: &str, group| Item { path: p.into(), out: false, group };
        let items = [item("none", None), item("a1", Some(1)), item("b1", Some(2)), item("a2", Some(1)), item("lost", Some(99))];
        assert_eq!(visible_indices(&items, &groups, GroupView::All), [0, 1, 2, 3, 4]);
        assert_eq!(visible_indices(&items, &groups, GroupView::Ungrouped), [0, 4]);
        assert_eq!(visible_indices(&items, &groups, GroupView::Group(1)), [1, 3]);
        assert_eq!(visible_indices(&items, &groups, GroupView::Group(99)), Vec::<usize>::new());
    }

    #[test]
    fn moving_an_item_changes_only_group_and_position() {
        let item = |p: &str, group| Item { path: p.into(), out: false, group };
        let mut items = vec![item("none", None), item("a", Some(1)), item("b", Some(2)), item("c", Some(1))];
        assert!(move_item(&mut items, "b", Some(1), Some("c")));
        assert_eq!(paths(&items), ["none", "a", "b", "c"]);
        assert_eq!(items[2].group, Some(1));
        assert!(move_item(&mut items, "none", Some(2), None));
        assert_eq!(paths(&items), ["a", "b", "c", "none"]);
        assert_eq!(items[3].group, Some(2));
        assert!(!move_item(&mut items, "missing", None, None));
        assert_eq!(items.len(), 4);
    }

    #[test]
    fn dropping_an_item_before_itself_keeps_the_existing_order() {
        let item = |p: &str, group| Item { path: p.into(), out: false, group };
        let mut items = vec![item("a", None), item("b", None), item("c", None)];
        assert!(move_item(&mut items, "b", None, Some("b")));
        assert_eq!(paths(&items), ["a", "b", "c"]);
        assert!(move_item(&mut items, "b", Some(1), Some("b")));
        assert_eq!(paths(&items), ["a", "c", "b"]);
        assert_eq!(items[2].group, Some(1));
    }

    fn kept_name() -> String {
        crate::kept::test_file("shelf-none").to_string_lossy().into_owned()
    }

    #[test]
    fn names_are_the_last_part() {
        let name = |p: &str| Item { path: p.into(), out: false, group: None }.name();
        assert_eq!((name("D:/x/holiday.png").as_str(), name("D:/").as_str()), ("holiday.png", "D:/"));
    }
}
