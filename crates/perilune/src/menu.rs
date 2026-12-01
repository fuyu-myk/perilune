//! The macOS menu bar. Every item runs the same action as its shortcut and shows the
//! chord currently bound to it.

use perilune_config::AppAction;

pub fn action_for(id: &str) -> Option<AppAction> {
    AppAction::ALL
        .iter()
        .copied()
        .find(|action| action.id() == id)
}

#[cfg(target_os = "macos")]
pub use native::MenuBar;

#[cfg(not(target_os = "macos"))]
pub struct MenuBar;

#[cfg(not(target_os = "macos"))]
impl MenuBar {
    pub fn install(
        _bindings: &std::collections::BTreeMap<perilune_config::Chord, AppAction>,
    ) -> Option<Self> {
        None
    }

    pub fn refresh(
        &self,
        _bindings: &std::collections::BTreeMap<perilune_config::Chord, AppAction>,
    ) {
    }
}

#[cfg(target_os = "macos")]
mod native {
    use std::collections::BTreeMap;

    use muda::accelerator::{Key, KeyAccelerator, Modifiers, NamedKey};
    use muda::{AboutMetadata, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
    use perilune_config::{AppAction, Chord};

    use crate::events::{self, AppEvent};

    type Entry = Option<(&'static str, AppAction)>;

    const SHELL: &[Entry] = &[
        Some(("New Tab", AppAction::NewTab)),
        Some(("New Window", AppAction::NewWindow)),
        Some(("New Remote Tab…", AppAction::NewRemoteTab)),
        None,
        Some(("Split Right", AppAction::SplitRight)),
        Some(("Split Down", AppAction::SplitDown)),
        Some(("Move Pane to New Tab", AppAction::MovePaneToTab)),
        Some(("Move Pane to New Window", AppAction::MovePaneToWindow)),
        None,
        Some(("Rename Tab…", AppAction::RenameTab)),
        Some(("Add Tab to New Group", AppAction::AddTabToNewGroup)),
        Some(("Remove Tab from Group", AppAction::RemoveTabFromGroup)),
        None,
        Some(("Sessions…", AppAction::Sessions)),
        Some(("Watch Session…", AppAction::WatchSession)),
        Some(("End Session…", AppAction::EndSession)),
        None,
        Some(("Close Pane", AppAction::ClosePane)),
        Some(("Close Tab", AppAction::CloseTab)),
    ];

    const EDIT: &[Entry] = &[
        Some(("Copy", AppAction::Copy)),
        Some(("Paste", AppAction::Paste)),
        Some(("Copy Last Output", AppAction::CopyLastOutput)),
        None,
        Some(("Find…", AppAction::Find)),
        Some(("Hints…", AppAction::Hints)),
        Some(("Clear Scrollback", AppAction::ClearScrollback)),
    ];

    const VIEW: &[Entry] = &[
        Some(("Command Palette…", AppAction::Palette)),
        Some(("Agents…", AppAction::Agents)),
        Some(("Agents Sidebar", AppAction::AgentsSidebar)),
        Some(("Files Sidebar", AppAction::FilesSidebar)),
        Some(("History…", AppAction::History)),
        None,
        Some(("Bigger", AppAction::FontBigger)),
        Some(("Smaller", AppAction::FontSmaller)),
        Some(("Actual Size", AppAction::FontReset)),
        None,
        Some(("Zoom Pane", AppAction::ZoomPane)),
        Some(("Broadcast Input", AppAction::BroadcastInput)),
        Some(("Copy Mode", AppAction::CopyMode)),
        Some(("Previous Prompt", AppAction::PreviousPrompt)),
        Some(("Next Prompt", AppAction::NextPrompt)),
        Some(("Select Previous Block", AppAction::SelectPreviousBlock)),
        Some(("Select Next Block", AppAction::SelectNextBlock)),
        Some(("Fold Block", AppAction::FoldBlock)),
        Some(("Unfold All Blocks", AppAction::UnfoldAllBlocks)),
        None,
        Some(("Reload Settings", AppAction::ReloadConfig)),
    ];

    const WINDOW: &[Entry] = &[
        Some(("Show Next Tab", AppAction::NextTab)),
        Some(("Show Previous Tab", AppAction::PreviousTab)),
    ];

    /// Copy and paste stay with the focused widget, so text fields in the settings
    /// window keep them; the terminal receives them through its own key handling.
    const WIDGET_KEYS: &[AppAction] = &[AppAction::Copy, AppAction::Paste];

    pub struct MenuBar {
        _menu: Menu,
        items: Vec<(MenuItem, AppAction)>,
    }

    impl MenuBar {
        pub fn install(bindings: &BTreeMap<Chord, AppAction>) -> Option<Self> {
            MenuEvent::set_event_handler(Some(|event: MenuEvent| {
                events::send(AppEvent::Menu(event.id.0));
            }));
            let mut items = Vec::new();
            let menu = Menu::new();
            let appended = [
                app_menu(&mut items),
                section("Shell", SHELL, &mut items),
                section("Edit", EDIT, &mut items),
                view_menu(&mut items),
                window_menu(&mut items),
            ]
            .iter()
            .try_for_each(|submenu| menu.append(submenu));
            if let Err(err) = appended {
                eprintln!("perilune: could not build the menu bar: {err}");
                return None;
            }
            menu.init_for_nsapp();
            let bar = Self { _menu: menu, items };
            bar.refresh(bindings);
            Some(bar)
        }

        /// Shows the chords from the current config next to each item.
        pub fn refresh(&self, bindings: &BTreeMap<Chord, AppAction>) {
            for (item, action) in &self.items {
                let accelerator = (!WIDGET_KEYS.contains(action))
                    .then(|| bindings.iter().find(|(_, bound)| *bound == action))
                    .flatten()
                    .and_then(|(chord, _)| accelerator(chord));
                if let Err(err) = item.set_key_accelerator(accelerator) {
                    eprintln!("perilune: could not show a menu shortcut: {err}");
                }
            }
        }
    }

    fn accelerator(chord: &Chord) -> Option<KeyAccelerator> {
        let key = match chord.key.as_str() {
            "enter" => Key::Named(NamedKey::Enter),
            "tab" => Key::Named(NamedKey::Tab),
            "space" => Key::Character(" ".into()),
            "backspace" => Key::Named(NamedKey::Backspace),
            "escape" => Key::Named(NamedKey::Escape),
            "up" => Key::Named(NamedKey::ArrowUp),
            "down" => Key::Named(NamedKey::ArrowDown),
            "left" => Key::Named(NamedKey::ArrowLeft),
            "right" => Key::Named(NamedKey::ArrowRight),
            "minus" => Key::Character("-".into()),
            "plus" => Key::Character("+".into()),
            single if single.chars().count() == 1 => Key::Character(single.into()),
            _ => return None,
        };
        let mut mods = Modifiers::empty();
        mods.set(Modifiers::META, chord.modifiers.cmd);
        mods.set(Modifiers::CONTROL, chord.modifiers.ctrl);
        mods.set(Modifiers::ALT, chord.modifiers.alt);
        mods.set(Modifiers::SHIFT, chord.modifiers.shift);
        Some(KeyAccelerator::new(mods, key))
    }

    fn item(label: &str, action: AppAction, items: &mut Vec<(MenuItem, AppAction)>) -> MenuItem {
        let item = MenuItem::with_id(action.id(), label, true, None);
        items.push((item.clone(), action));
        item
    }

    fn submenu(title: &str, entries: &[&dyn IsMenuItem]) -> Submenu {
        let submenu = Submenu::new(title, true);
        if let Err(err) = submenu.append_items(entries) {
            eprintln!("perilune: could not build the {title} menu: {err}");
        }
        submenu
    }

    fn entries(list: &[Entry], items: &mut Vec<(MenuItem, AppAction)>) -> Vec<Box<dyn IsMenuItem>> {
        list.iter()
            .map(|entry| -> Box<dyn IsMenuItem> {
                match entry {
                    Some((label, action)) => Box::new(item(label, *action, items)),
                    None => Box::new(PredefinedMenuItem::separator()),
                }
            })
            .collect()
    }

    fn section(title: &str, list: &[Entry], items: &mut Vec<(MenuItem, AppAction)>) -> Submenu {
        let built = entries(list, items);
        let refs: Vec<&dyn IsMenuItem> = built.iter().map(AsRef::as_ref).collect();
        submenu(title, &refs)
    }

    fn app_menu(items: &mut Vec<(MenuItem, AppAction)>) -> Submenu {
        let about = AboutMetadata {
            name: Some("Perilune".into()),
            version: Some(env!("CARGO_PKG_VERSION").into()),
            ..AboutMetadata::default()
        };
        submenu(
            "Perilune",
            &[
                &PredefinedMenuItem::about(Some("About Perilune"), Some(about)),
                &item("Check for Updates…", AppAction::CheckForUpdates, items),
                &PredefinedMenuItem::separator(),
                &item("Settings…", AppAction::Settings, items),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::services(None),
                &PredefinedMenuItem::separator(),
                &PredefinedMenuItem::hide(Some("Hide Perilune")),
                &PredefinedMenuItem::hide_others(None),
                &PredefinedMenuItem::show_all(None),
                &PredefinedMenuItem::separator(),
                &item("Quit Perilune", AppAction::Quit, items),
            ],
        )
    }

    fn view_menu(items: &mut Vec<(MenuItem, AppAction)>) -> Submenu {
        let built = entries(VIEW, items);
        let mut refs: Vec<&dyn IsMenuItem> = built.iter().map(AsRef::as_ref).collect();
        let separator = PredefinedMenuItem::separator();
        let fullscreen = PredefinedMenuItem::fullscreen(None);
        refs.extend([&separator as &dyn IsMenuItem, &fullscreen]);
        submenu("View", &refs)
    }

    fn window_menu(items: &mut Vec<(MenuItem, AppAction)>) -> Submenu {
        let built = entries(WINDOW, items);
        let minimize = PredefinedMenuItem::minimize(None);
        let zoom = PredefinedMenuItem::maximize(Some("Zoom"));
        let separator = PredefinedMenuItem::separator();
        let front = PredefinedMenuItem::bring_all_to_front(None);
        let mut refs: Vec<&dyn IsMenuItem> = vec![&minimize, &zoom, &separator];
        refs.extend(built.iter().map(AsRef::as_ref));
        let separator_end = PredefinedMenuItem::separator();
        refs.extend([&separator_end as &dyn IsMenuItem, &front]);
        let window = submenu("Window", &refs);
        window.set_as_windows_menu_for_nsapp();
        window
    }
}
