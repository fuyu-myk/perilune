//! Perilune: a native terminal whose panes are persistent sessions.

mod a11y;
mod actions;
mod agents;
mod agents_sidebar;
mod app;
mod binaries;
mod blocks;
mod chrome;
mod clipboard_read;
mod colors;
mod copy_mode;
mod dialog;
mod dividers;
mod drawn_menu;
#[cfg(debug_assertions)]
mod drive;
mod events;
mod files;
mod folds;
mod glass;
mod grid;
mod groups;
mod hints;
mod hotkey;
mod identity;
mod input;
mod keys;
mod layout;
mod lifecycle;
mod login_path;
mod marks;
mod menu;
mod mouse;
mod named_layout;
mod notify;
mod overlay;
mod palette;
mod pane;
mod quick;
mod remote_tab;
mod remote_view;
mod search;
mod secure;
mod settings;
mod tab_bar;
mod tab_dots;
mod tab_drag;
mod tab_edit;
mod tab_eyes;
mod tab_lines;
mod tab_menu;
mod tab_popover;
mod terminal_view;
mod triggers;
mod tui;
mod unpack;
mod updates;
mod viewers;
mod workspace;

fn main() -> iced::Result {
    iced::daemon(app::boot, app::App::update, app::App::view)
        .title(app::App::title)
        .theme(app::App::theme)
        .style(app::App::style)
        .subscription(app::App::subscription)
        .antialiasing(false)
        .run()
}
