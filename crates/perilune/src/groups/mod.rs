//! Tab groups: a name and a colour shown as a chip before the group's tabs, which always
//! sit side by side, and folding a group away behind its chip.

use std::fmt;
use std::ops::Range;
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};

pub use perilune_config::GroupColor;

use crate::workspace::{Tab, WindowState};

#[cfg(test)]
mod tests;

/// The longest tab or group name kept, in characters.
pub const MAX_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GroupId(u32);

impl GroupId {
    /// An id no other group has had while the app runs, so a group keeps it in any window.
    fn fresh() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

impl fmt::Display for GroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for GroupId {
    type Err = std::num::ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub id: GroupId,
    /// As typed; `label` is what shows.
    pub name: String,
    pub color: GroupColor,
    /// Folded away behind its chip.
    pub collapsed: bool,
}

impl Group {
    pub fn new(name: &str, color: GroupColor, collapsed: bool) -> Self {
        Self {
            id: GroupId::fresh(),
            name: clean_name(name),
            color,
            collapsed,
        }
    }

    /// The name to show, if it has one.
    pub fn label(&self) -> Option<&str> {
        let name = self.name.trim();
        (!name.is_empty()).then_some(name)
    }
}

/// A name as typed, less control characters and cut to `MAX_NAME_CHARS`.
pub fn clean_name(input: &str) -> String {
    input
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_CHARS)
        .collect()
}

impl Tab {
    /// Names the tab; an empty name brings back the automatic title.
    pub fn rename(&mut self, input: &str) {
        let cleaned = clean_name(input);
        let name = cleaned.trim();
        self.name = (!name.is_empty()).then(|| name.to_owned());
    }

    /// Its name, or else the `automatic` title.
    pub fn title(&self, automatic: impl FnOnce() -> String) -> String {
        self.name.clone().unwrap_or_else(automatic)
    }
}

impl WindowState {
    pub fn group(&self, id: GroupId) -> Option<&Group> {
        self.groups.iter().find(|group| group.id == id)
    }

    fn group_mut(&mut self, id: GroupId) -> Option<&mut Group> {
        self.groups.iter_mut().find(|group| group.id == id)
    }

    /// Where a group's tabs are.
    pub fn run(&self, id: GroupId) -> Option<Range<usize>> {
        let start = self.tabs.iter().position(|tab| tab.group == Some(id))?;
        let count = self.tabs[start..]
            .iter()
            .take_while(|tab| tab.group == Some(id))
            .count();
        Some(start..start + count)
    }

    /// Whether a tab shows in the tab bar, which it does unless its group is folded.
    pub fn shown(&self, index: usize) -> bool {
        self.tabs.get(index).is_some_and(|tab| {
            tab.group
                .and_then(|id| self.group(id))
                .is_none_or(|group| !group.collapsed)
        })
    }

    /// Puts a tab in a new group of the next unused colour, taking it out of its own.
    pub fn new_group(&mut self, tab: usize) -> Option<GroupId> {
        let tab = self.remove_from_group(tab)?;
        let group = Group::new("", self.next_color(), false);
        let id = group.id;
        self.groups.push(group);
        self.tabs[tab].group = Some(id);
        Some(id)
    }

    fn next_color(&self) -> GroupColor {
        let used = |color: &GroupColor| self.groups.iter().any(|group| group.color == *color);
        GroupColor::ALL
            .into_iter()
            .find(|color| !used(color))
            .unwrap_or(GroupColor::ALL[self.groups.len() % GroupColor::ALL.len()])
    }

    /// Moves a tab to the end of a group and into it, unfolding the group; returns
    /// where the tab went.
    pub fn add_to_group(&mut self, tab: usize, id: GroupId) -> Option<usize> {
        let run = self.run(id)?;
        if self.tabs.get(tab)?.group == Some(id) {
            return Some(tab);
        }
        let last = run.end - 1;
        let to = if tab < last { last } else { last + 1 };
        self.tabs[tab].group = Some(id);
        self.move_tab(tab, to);
        if let Some(group) = self.group_mut(id) {
            group.collapsed = false;
        }
        self.prune_groups();
        Some(to)
    }

    /// Takes a tab out of its group. From the middle of the group it moves after it, so
    /// the rest stay together; returns where it went.
    pub fn remove_from_group(&mut self, tab: usize) -> Option<usize> {
        let Some(id) = self.tabs.get(tab)?.group else {
            return Some(tab);
        };
        let to = match self.run(id) {
            Some(run) if run.start < tab && tab + 1 < run.end => run.end - 1,
            _ => tab,
        };
        self.tabs[tab].group = None;
        self.move_tab(tab, to);
        self.prune_groups();
        Some(to)
    }

    /// Ends a group, leaving its tabs where they are.
    pub fn ungroup(&mut self, id: GroupId) {
        for tab in &mut self.tabs {
            if tab.group == Some(id) {
                tab.group = None;
            }
        }
        self.groups.retain(|group| group.id != id);
    }

    pub fn rename_group(&mut self, id: GroupId, input: &str) {
        if let Some(group) = self.group_mut(id) {
            group.name = clean_name(input);
        }
    }

    pub fn recolor_group(&mut self, id: GroupId, color: GroupColor) {
        if let Some(group) = self.group_mut(id) {
            group.color = color;
        }
    }

    /// Folds a group away or brings it back. Folding the group of the tab in front
    /// brings the nearest tab outside it forward, and with none it stays open.
    pub fn toggle_collapsed(&mut self, id: GroupId) {
        let Some(collapsed) = self.group(id).map(|group| group.collapsed) else {
            return;
        };
        if !collapsed && let Some(run) = self.run(id).filter(|run| run.contains(&self.active)) {
            match self.nearest_shown(self.active, |index| !run.contains(&index)) {
                Some(index) => self.active = index,
                None => return,
            }
        }
        if let Some(group) = self.group_mut(id) {
            group.collapsed = !collapsed;
        }
    }

    /// The shown tab nearest `from` that `allowed` accepts, the later one on a tie.
    fn nearest_shown(&self, from: usize, allowed: impl Fn(usize) -> bool) -> Option<usize> {
        let fits = |index: &usize| allowed(*index) && self.shown(*index);
        let after = (from + 1..self.tabs.len()).find(fits);
        let before = (0..from).rev().find(fits);
        match (before, after) {
            (Some(before), Some(after)) if from - before < after - from => Some(before),
            (before, after) => after.or(before),
        }
    }

    /// A group's tabs, last first, so closing them one by one keeps the rest in place.
    pub fn closing_order(&self, id: GroupId) -> Vec<usize> {
        (0..self.tabs.len())
            .rev()
            .filter(|index| self.tabs[*index].group == Some(id))
            .collect()
    }

    /// Adds `tab` at the end of a group, in front, unfolding the group.
    pub fn insert_in_group(&mut self, mut tab: Tab, id: GroupId) -> Option<usize> {
        let at = self.run(id)?.end;
        tab.group = Some(id);
        self.tabs.insert(at, tab);
        self.active = at;
        if let Some(group) = self.group_mut(id) {
            group.collapsed = false;
        }
        Some(at)
    }

    /// Takes a group and its tabs out of the window, for another.
    pub fn take_group(&mut self, id: GroupId) -> Option<(Group, Vec<Tab>)> {
        let run = self.run(id)?;
        let position = self.groups.iter().position(|group| group.id == id)?;
        let group = self.groups.remove(position);
        let tabs: Vec<Tab> = self.tabs.drain(run.clone()).collect();
        if run.contains(&self.active) {
            self.active = run.start;
        } else if self.active >= run.end {
            self.active -= run.len();
        }
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        self.normalize_groups();
        Some((group, tabs))
    }

    /// Moves tab `from` into the gap before tab `slot` (or after the last tab) and into
    /// `group`, the group the drop was aimed at, if it lands beside that group's tabs.
    /// Landing between two tabs of a group, it joins that group whatever the aim.
    pub fn drop_tab(&mut self, from: usize, slot: usize, group: Option<GroupId>) -> bool {
        if from >= self.tabs.len() || slot > self.tabs.len() {
            return false;
        }
        let to = if slot > from { slot - 1 } else { slot };
        self.move_tab(from, to);
        let left = to.checked_sub(1).and_then(|index| self.tabs[index].group);
        let right = self.tabs.get(to + 1).and_then(|tab| tab.group);
        let alone = |id: GroupId| {
            !self
                .tabs
                .iter()
                .enumerate()
                .any(|(index, tab)| index != to && tab.group == Some(id))
        };
        let beside = |id: &GroupId| {
            self.group(*id).is_some() && (left == Some(*id) || right == Some(*id) || alone(*id))
        };
        self.tabs[to].group = match (left, right) {
            (Some(left), Some(right)) if left == right => Some(left),
            _ => group.filter(beside),
        };
        self.prune_groups();
        self.settle_active();
        true
    }

    /// Repairs groups that came from outside, such as a saved layout: forgets unknown
    /// groups, gathers each group's tabs after its first and drops empty groups.
    pub fn normalize_groups(&mut self) {
        let known: Vec<GroupId> = self.groups.iter().map(|group| group.id).collect();
        for tab in &mut self.tabs {
            if tab.group.is_some_and(|id| !known.contains(&id)) {
                tab.group = None;
            }
        }
        let count = self.tabs.len();
        let mut order = Vec::with_capacity(count);
        let mut placed = Vec::new();
        for (index, tab) in self.tabs.iter().enumerate() {
            match tab.group {
                None => order.push(index),
                Some(id) if !placed.contains(&id) => {
                    placed.push(id);
                    order.extend((index..count).filter(|at| self.tabs[*at].group == Some(id)));
                }
                Some(_) => {}
            }
        }
        let active = order.iter().position(|index| *index == self.active);
        let mut slots: Vec<Option<Tab>> = self.tabs.drain(..).map(Some).collect();
        self.tabs = order
            .into_iter()
            .filter_map(|index| slots.get_mut(index).and_then(Option::take))
            .collect();
        self.active = active.unwrap_or(0);
        self.prune_groups();
        self.settle_active();
    }

    /// Forgets groups left without tabs.
    pub(crate) fn prune_groups(&mut self) {
        let tabs = &self.tabs;
        self.groups
            .retain(|group| tabs.iter().any(|tab| tab.group == Some(group.id)));
    }

    /// Keeps the tab in front in sight: the nearest shown tab comes forward instead of a
    /// folded one, or its group unfolds when no tab shows.
    pub(crate) fn settle_active(&mut self) {
        if self.tabs.is_empty() || self.shown(self.active) {
            return;
        }
        match self.nearest_shown(self.active, |_| true) {
            Some(index) => self.active = index,
            None => self.reveal_active(),
        }
    }

    /// Unfolds the group of the tab in front.
    pub(crate) fn reveal_active(&mut self) {
        let id = self.active_tab().and_then(|tab| tab.group);
        if let Some(group) = id.and_then(|id| self.group_mut(id)) {
            group.collapsed = false;
        }
    }

    /// Where a new tab goes: after the tab in front, or after the group it lands inside.
    pub(crate) fn new_tab_place(&self) -> usize {
        let at = (self.active + 1).min(self.tabs.len());
        let inside = at
            .checked_sub(1)
            .and_then(|before| self.tabs[before].group)
            .filter(|id| self.tabs.get(at).is_some_and(|tab| tab.group == Some(*id)));
        inside.and_then(|id| self.run(id)).map_or(at, |run| run.end)
    }

    /// Moves a tab to `to`, its place once moved, keeping the same tab in front.
    fn move_tab(&mut self, from: usize, to: usize) {
        if from == to {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = shifted(self.active, from, to);
    }
}

/// Where the tab at `index` is once the tab at `from` moves to `to`.
fn shifted(index: usize, from: usize, to: usize) -> usize {
    if index == from {
        to
    } else if from < index && index <= to {
        index - 1
    } else if to <= index && index < from {
        index + 1
    } else {
        index
    }
}
