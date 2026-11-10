use perilune_config::GroupColor;

use super::{GroupId, MAX_NAME_CHARS};
use crate::pane::PaneId;
use crate::workspace::{Tab, WindowState};

/// A window of tabs showing panes 1 to `count`, the first in front.
fn window(count: PaneId) -> WindowState {
    let mut state = WindowState::new();
    state.tabs = (1..=count).map(Tab::new).collect();
    state
}

fn order(state: &WindowState) -> Vec<PaneId> {
    state.tabs.iter().filter_map(Tab::focused_pane).collect()
}

fn membership(state: &WindowState) -> Vec<Option<GroupId>> {
    state.tabs.iter().map(|tab| tab.group).collect()
}

fn index_of(state: &WindowState, pane: PaneId) -> usize {
    state.locate(pane).unwrap()
}

fn active_pane(state: &WindowState) -> PaneId {
    state.active_tab().and_then(Tab::focused_pane).unwrap()
}

/// Every group's tabs sit side by side, and every group has some.
fn assert_contiguous(state: &WindowState) {
    for group in &state.groups {
        let members: Vec<usize> = (0..state.tabs.len())
            .filter(|index| state.tabs[*index].group == Some(group.id))
            .collect();
        assert!(!members.is_empty(), "{:?} has no tabs", group.id);
        let first = members[0];
        assert_eq!(
            members,
            (first..first + members.len()).collect::<Vec<_>>(),
            "{:?} is split: {:?}",
            group.id,
            membership(state)
        );
    }
    for tab in &state.tabs {
        if let Some(id) = tab.group {
            assert!(state.group(id).is_some(), "{id:?} is not a group");
        }
    }
}

/// Puts the tabs showing `panes` in a new group, in that order after the first.
fn group_of(state: &mut WindowState, panes: &[PaneId]) -> GroupId {
    let group = state.new_group(index_of(state, panes[0])).unwrap();
    for pane in &panes[1..] {
        state.add_to_group(index_of(state, *pane), group).unwrap();
    }
    group
}

#[test]
fn a_new_group_holds_the_tab_and_takes_the_next_unused_colour() {
    let mut state = window(3);
    let grey = state.new_group(1).unwrap();
    assert_eq!(membership(&state), [None, Some(grey), None]);
    assert_eq!(state.group(grey).unwrap().color, GroupColor::Grey);
    assert_eq!(state.group(grey).unwrap().label(), None, "unnamed");
    let blue = state.new_group(2).unwrap();
    assert_ne!(grey, blue);
    assert_eq!(state.group(blue).unwrap().color, GroupColor::Blue);
    state.ungroup(grey);
    let again = state.new_group(0).unwrap();
    assert_eq!(state.group(again).unwrap().color, GroupColor::Grey);
    assert_eq!(state.new_group(9), None, "no such tab");
}

#[test]
fn colours_cycle_once_all_nine_are_taken() {
    let mut state = window(11);
    let colors: Vec<GroupColor> = (0..11)
        .map(|index| {
            let id = state.new_group(index).unwrap();
            state.group(id).unwrap().color
        })
        .collect();
    assert_eq!(colors[..9], GroupColor::ALL);
    assert_eq!(colors[9..], [GroupColor::Grey, GroupColor::Blue]);
}

#[test]
fn adding_a_tab_moves_it_to_the_end_of_the_group() {
    let mut state = window(5);
    let group = state.new_group(0).unwrap();
    state.select(3);
    assert_eq!(state.add_to_group(3, group), Some(1));
    assert_eq!(order(&state), [1, 4, 2, 3, 5]);
    assert_eq!(
        membership(&state),
        [Some(group), Some(group), None, None, None]
    );
    assert_eq!(active_pane(&state), 4, "the selection follows the tab");
    assert_eq!(state.add_to_group(4, group), Some(2));
    assert_eq!(order(&state), [1, 4, 5, 2, 3]);
    assert_eq!(state.add_to_group(1, group), Some(1), "already in it");
    assert_contiguous(&state);
}

#[test]
fn adding_a_tab_to_a_folded_group_unfolds_it() {
    let mut state = window(3);
    let group = state.new_group(0).unwrap();
    state.select(2);
    state.toggle_collapsed(group);
    assert!(state.group(group).unwrap().collapsed);
    state.add_to_group(1, group);
    assert!(!state.group(group).unwrap().collapsed);
}

#[test]
fn a_tab_taken_from_the_middle_of_a_group_goes_after_it() {
    let mut state = window(4);
    let group = group_of(&mut state, &[1, 2, 3]);
    assert_eq!(state.remove_from_group(1), Some(2));
    assert_eq!(order(&state), [1, 3, 2, 4]);
    assert_eq!(membership(&state), [Some(group), Some(group), None, None]);
    assert_eq!(state.remove_from_group(0), Some(0), "the first stays put");
    assert_eq!(membership(&state), [None, Some(group), None, None]);
    assert_eq!(state.remove_from_group(3), Some(3), "not in a group");
    assert_contiguous(&state);
}

#[test]
fn a_group_with_no_tabs_left_disappears() {
    let mut state = window(4);
    let lone = state.new_group(0).unwrap();
    state.remove_from_group(0);
    assert!(state.group(lone).is_none(), "its only tab left");

    let first = group_of(&mut state, &[1, 2]);
    let second = state.new_group(index_of(&state, 3)).unwrap();
    state.add_to_group(index_of(&state, 1), second);
    state.add_to_group(index_of(&state, 2), second);
    assert!(
        state.group(first).is_none(),
        "its tabs went to another group"
    );

    state.close_tab(index_of(&state, 1));
    state.close_tab(index_of(&state, 2));
    assert!(state.group(second).is_some());
    state.close_tab(index_of(&state, 3));
    assert!(state.group(second).is_none(), "its tabs closed");
    assert!(state.groups.is_empty());
}

#[test]
fn ungrouping_keeps_the_tabs_where_they_are() {
    let mut state = window(3);
    let group = group_of(&mut state, &[2, 3]);
    state.ungroup(group);
    assert_eq!(order(&state), [1, 2, 3]);
    assert_eq!(membership(&state), [None, None, None]);
    assert!(state.groups.is_empty());
}

#[test]
fn folding_the_group_of_the_tab_in_front_leaves_it_in_front() {
    let mut state = window(5);
    let group = group_of(&mut state, &[2, 3]);
    state.select(2);
    state.toggle_collapsed(group);
    assert!(state.group(group).unwrap().collapsed);
    assert_eq!(active_pane(&state), 3, "only the tab bar hides it");
    assert!(!state.shown(1) && !state.shown(2));
    state.toggle_collapsed(group);
    assert!(!state.group(group).unwrap().collapsed);
    assert_eq!(active_pane(&state), 3);

    let mut state = window(2);
    let group = group_of(&mut state, &[1, 2]);
    state.toggle_collapsed(group);
    assert!(
        state.group(group).unwrap().collapsed,
        "even with no tab outside it"
    );
    assert_eq!(active_pane(&state), 1);
}

#[test]
fn cycling_from_a_folded_tab_in_front_goes_to_the_next_tab_in_sight() {
    let mut state = window(4);
    let group = group_of(&mut state, &[2, 3]);
    state.select(1);
    state.toggle_collapsed(group);
    state.cycle(true);
    assert_eq!(active_pane(&state), 4, "past the folded tabs");
    state.cycle(true);
    assert_eq!(active_pane(&state), 1);
    state.cycle(false);
    assert_eq!(active_pane(&state), 4);
    state.select(1);
    assert!(!state.group(group).unwrap().collapsed, "chosen, it unfolds");
    assert_eq!(active_pane(&state), 2);

    let mut state = window(2);
    let group = group_of(&mut state, &[1, 2]);
    state.toggle_collapsed(group);
    state.cycle(true);
    assert_eq!(active_pane(&state), 1, "nothing else in sight");
}

#[test]
fn closing_the_front_tab_brings_a_tab_in_sight_forward_when_there_is_one() {
    let mut state = window(4);
    let group = group_of(&mut state, &[2, 3]);
    state.select(3);
    state.toggle_collapsed(group);
    state.select(0);
    state.close_tab(0);
    assert_eq!(active_pane(&state), 4, "past the folded group");
    assert!(state.group(group).unwrap().collapsed);

    let mut state = window(3);
    let group = group_of(&mut state, &[2, 3]);
    state.toggle_collapsed(group);
    state.close_tab(0);
    assert_eq!(state.active_tab().and_then(|tab| tab.group), Some(group));
    assert!(
        state.group(group).unwrap().collapsed,
        "only folded tabs are left, and they stay folded"
    );
}

#[test]
fn closing_another_tab_leaves_a_folded_tab_in_front() {
    let mut state = window(4);
    let group = group_of(&mut state, &[2, 3]);
    state.select(2);
    state.toggle_collapsed(group);
    state.close_tab(0);
    assert_eq!(active_pane(&state), 3);
    state.drop_tab(index_of(&state, 4), 0, None);
    assert_eq!(active_pane(&state), 3, "a drag elsewhere leaves it too");
    assert!(state.group(group).unwrap().collapsed);
}

#[test]
fn new_tabs_open_after_the_group_of_the_tab_in_front() {
    let mut state = window(4);
    let group = group_of(&mut state, &[1, 2, 3]);
    state.select(0);
    state.add_tab(9);
    assert_eq!(order(&state), [1, 2, 3, 9, 4]);
    assert_eq!(
        membership(&state),
        [Some(group), Some(group), Some(group), None, None]
    );
    assert_eq!(active_pane(&state), 9);
    state.add_tab(10);
    assert_eq!(
        order(&state),
        [1, 2, 3, 9, 10, 4],
        "as before, outside groups"
    );
}

#[test]
fn a_new_tab_in_a_group_lands_at_its_end_in_front() {
    let mut state = window(3);
    let group = group_of(&mut state, &[1, 2]);
    state.toggle_collapsed(group);
    assert_eq!(state.insert_in_group(Tab::new(9), group), Some(2));
    assert_eq!(order(&state), [1, 2, 9, 3]);
    assert_eq!(state.tabs[2].group, Some(group));
    assert_eq!(active_pane(&state), 9);
    assert!(!state.group(group).unwrap().collapsed);
    assert_eq!(state.insert_in_group(Tab::new(10), GroupId(u32::MAX)), None);
}

#[test]
fn closing_a_group_closes_its_tabs_last_first() {
    let mut state = window(5);
    let group = group_of(&mut state, &[2, 3, 4]);
    assert_eq!(state.closing_order(group), [3, 2, 1]);
    assert!(state.closing_order(GroupId(u32::MAX)).is_empty());
    for index in state.closing_order(group) {
        state.close_tab(index);
    }
    assert_eq!(order(&state), [1, 5]);
    assert!(state.groups.is_empty());
}

#[test]
fn a_group_moved_out_takes_its_tabs_and_leaves_a_valid_selection() {
    let mut state = window(4);
    let group = group_of(&mut state, &[2, 3]);
    state.select(2);
    let (moved, tabs) = state.take_group(group).unwrap();
    assert_eq!(moved.id, group);
    assert_eq!(
        tabs.iter()
            .filter_map(Tab::focused_pane)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    assert_eq!(order(&state), [1, 4]);
    assert!(state.groups.is_empty());
    assert!(state.active < state.tabs.len());
    assert!(state.take_group(group).is_none());
}

#[test]
fn a_tab_dropped_between_two_tabs_of_a_group_always_joins_it() {
    let mut state = window(5);
    let group = group_of(&mut state, &[2, 3, 4]);
    assert!(state.drop_tab(4, 2, None));
    assert_eq!(order(&state), [1, 2, 5, 3, 4]);
    assert_eq!(state.tabs[2].group, Some(group), "it would split the group");
    assert_contiguous(&state);
}

#[test]
fn a_drop_joins_the_group_it_was_aimed_at_when_it_lands_beside_it() {
    let mut state = window(3);
    let group = group_of(&mut state, &[1]);
    assert!(state.drop_tab(1, 1, Some(group)), "where it was");
    assert_eq!(order(&state), [1, 2, 3]);
    assert_eq!(state.tabs[1].group, Some(group));
    assert!(state.drop_tab(2, 0, Some(group)), "first in the group");
    assert_eq!(order(&state), [3, 1, 2]);
    assert_eq!(membership(&state), [Some(group); 3]);

    let mut state = window(4);
    let first = group_of(&mut state, &[1, 2]);
    let second = group_of(&mut state, &[3]);
    assert!(state.drop_tab(3, 2, None));
    assert_eq!(order(&state), [1, 2, 4, 3]);
    assert_eq!(
        membership(&state),
        [Some(first), Some(first), None, Some(second)]
    );
    assert!(state.drop_tab(2, 2, Some(second)));
    assert_eq!(state.tabs[2].group, Some(second));
    assert_contiguous(&state);
}

#[test]
fn a_drop_aimed_at_a_group_it_does_not_land_beside_is_refused() {
    let mut state = window(4);
    let group = group_of(&mut state, &[1]);
    assert!(state.drop_tab(3, 3, Some(group)));
    assert_eq!(state.tabs[3].group, None);
    assert!(state.drop_tab(1, 2, Some(GroupId(u32::MAX))));
    assert_eq!(state.tabs[1].group, None, "no such group");
    assert_contiguous(&state);
}

#[test]
fn a_drop_aimed_at_no_group_takes_the_tab_out_of_its_own() {
    let mut state = window(4);
    let group = group_of(&mut state, &[1, 2, 3]);
    assert!(state.drop_tab(1, 4, None));
    assert_eq!(order(&state), [1, 3, 4, 2]);
    assert_eq!(state.tabs[3].group, None);
    assert_eq!(state.tabs[1].group, Some(group));
    assert!(
        state.drop_tab(1, 2, None),
        "the end of its group, aimed outside"
    );
    assert_eq!(order(&state), [1, 3, 4, 2]);
    assert_eq!(state.tabs[1].group, None);
    let last = state.new_group(3).unwrap();
    assert!(state.drop_tab(3, 0, None));
    assert!(state.group(last).is_none(), "its only tab left it");
    assert!(!state.drop_tab(9, 0, None));
    assert!(!state.drop_tab(0, 9, None));
    assert_contiguous(&state);
}

#[test]
fn the_only_tab_of_a_group_keeps_it_wherever_it_goes() {
    let mut state = window(3);
    let group = group_of(&mut state, &[2]);
    assert!(state.drop_tab(1, 3, Some(group)));
    assert_eq!(order(&state), [1, 3, 2]);
    assert_eq!(state.tabs[2].group, Some(group));
}

#[test]
fn groups_stay_together_through_adds_removals_and_drags() {
    let mut state = window(8);
    let a = group_of(&mut state, &[1, 2, 3]);
    let b = group_of(&mut state, &[5, 6]);
    state.add_to_group(index_of(&state, 7), a);
    assert_contiguous(&state);
    state.add_to_group(index_of(&state, 2), b);
    assert_contiguous(&state);
    state.drop_tab(index_of(&state, 1), 7, None);
    assert_contiguous(&state);
    state.drop_tab(index_of(&state, 8), 0, Some(a));
    assert_contiguous(&state);
    state.remove_from_group(index_of(&state, 5));
    assert_contiguous(&state);
    state.new_group(index_of(&state, 6));
    assert_contiguous(&state);
    for from in 0..8 {
        for slot in 0..=8 {
            let groups: Vec<Option<GroupId>> = std::iter::once(None)
                .chain(state.groups.iter().map(|group| Some(group.id)))
                .collect();
            for group in groups {
                state.drop_tab(from, slot, group);
                assert_contiguous(&state);
            }
        }
    }
    assert_eq!(state.tabs.len(), 8);
}

#[test]
fn normalizing_gathers_scattered_tabs_and_drops_unknown_groups() {
    let mut state = window(5);
    let group = group_of(&mut state, &[1]);
    state.tabs[3].group = Some(group);
    state.tabs[4].group = Some(GroupId(u32::MAX - 1));
    state.select(3);
    state.normalize_groups();
    assert_eq!(order(&state), [1, 4, 2, 3, 5]);
    assert_eq!(
        membership(&state),
        [Some(group), Some(group), None, None, None]
    );
    assert_eq!(active_pane(&state), 4);
    assert_contiguous(&state);
}

#[test]
fn an_empty_name_brings_back_the_automatic_title() {
    let mut tab = Tab::new(1);
    let automatic = || "zsh".to_owned();
    assert_eq!(tab.title(automatic), "zsh");
    tab.rename("  build \u{7}server ");
    assert_eq!(tab.name.as_deref(), Some("build server"));
    assert_eq!(tab.title(automatic), "build server");
    tab.rename("   ");
    assert_eq!(tab.name, None);
    assert_eq!(tab.title(automatic), "zsh");
    tab.rename(&"x".repeat(500));
    assert_eq!(
        tab.name.map(|name| name.chars().count()),
        Some(MAX_NAME_CHARS)
    );
}

#[test]
fn group_names_are_trimmed_only_for_showing() {
    let mut state = window(1);
    let group = state.new_group(0).unwrap();
    state.rename_group(group, "Read ");
    assert_eq!(state.group(group).unwrap().name, "Read ", "as typed");
    assert_eq!(state.group(group).unwrap().label(), Some("Read"));
    state.rename_group(group, " \u{1b} ");
    assert_eq!(state.group(group).unwrap().label(), None);
    state.recolor_group(group, GroupColor::Cyan);
    assert_eq!(state.group(group).unwrap().color, GroupColor::Cyan);
}
