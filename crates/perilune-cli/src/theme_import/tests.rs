use super::*;

const ITERM: &str = include_str!("night.itermcolors");
const KITTY: &str = "# A light theme\nforeground #3c3836\nbackground   #fbf1c7\ncursor #3c3836\nselection_background #d5c4a1\ncolor0 #fbf1c7\ncolor1 #cc241d\ncolor2 #98971a\ncolor3 #d79921\ncolor4 #458588\ncolor5 #b16286\ncolor6 #689d6a\ncolor7 #7c6f64\ncolor8 #928374\ncolor9 #9d0006\ncolor10 #79740e\ncolor11 #b57614\ncolor12 #076678\ncolor13 #8f3f71\ncolor14 #427b58\ncolor15 #3c3836\nurl_color #458588\n";

fn paths(root: &Path) -> Paths {
    let base = root.to_path_buf();
    Paths::from_lookup(|key| match key {
        "HOME" => Some(base.clone()),
        "PERILUNE_RUNTIME_DIR" => Some(base.join("run")),
        "PERILUNE_DATA_DIR" => Some(base.join("data")),
        "PERILUNE_CACHE_DIR" => Some(base.join("cache")),
        "PERILUNE_CONFIG" => Some(base.join("config.toml")),
        _ => None,
    })
    .expect("paths")
}

#[test]
fn iterm_colours_are_read_from_their_components() {
    let colors = iterm(ITERM);
    assert_eq!(colors.named.get("background"), Some(&Rgb(26, 27, 38)));
    assert_eq!(
        colors.named.get("selection_background"),
        Some(&Rgb(51, 69, 125))
    );
    assert_eq!(colors.named.get("red").map(|rgb| rgb.0), Some(17));
    assert_eq!(colors.named.len(), 19);
}

#[test]
fn kitty_lines_are_read_and_names_it_does_not_share_skipped() {
    let colors = kitty(KITTY).expect("a kitty theme");
    assert_eq!(colors.named.get("background"), Some(&Rgb(0xfb, 0xf1, 0xc7)));
    assert_eq!(
        colors.named.get("bright_white"),
        Some(&Rgb(0x3c, 0x38, 0x36))
    );
    assert!(!colors.named.contains_key("url_color"));
    assert!(kitty("hello world\n").is_err());
}

#[test]
fn themes_are_light_or_dark_by_their_background() {
    let dark = theme_toml("Night", &iterm(ITERM)).expect("a theme");
    assert!(dark.contains("variant = \"dark\""), "{dark}");
    let light = theme_toml("Paper", &kitty(KITTY).expect("a theme")).expect("a theme");
    assert!(light.contains("variant = \"light\""), "{light}");
    assert!(
        light.contains("cursor_text = \"#fbf1c7\""),
        "the background stands in"
    );
}

#[test]
fn a_theme_missing_colours_says_which() {
    let err = theme_toml(
        "Half",
        &kitty("background #000000\ncolor1 #ff0000\n").expect("lines"),
    )
    .expect_err("incomplete");
    assert!(err.to_string().contains("foreground"), "{err}");
}

#[test]
fn names_become_plain_ids() {
    assert_eq!(theme_id("Tokyo Night (Storm)"), "tokyo-night-storm");
    assert_eq!(theme_id("../../etc"), "etc");
    assert_eq!(theme_id("!!!"), "");
}

#[test]
fn an_imported_theme_loads_and_is_not_replaced_by_accident() {
    let root = tempfile::tempdir().expect("a temp dir");
    let paths = paths(root.path());
    let file = root.path().join("Night Owl.itermcolors");
    std::fs::write(&file, ITERM).expect("a theme file");
    let import = || {
        run(
            &paths,
            ThemeCommand::Import {
                file: file.clone(),
                name: None,
                force: false,
            },
        )
    };
    assert_eq!(import().expect("imported"), ExitCode::SUCCESS);
    let theme = Theme::resolve("night-owl", &paths.themes_dir()).expect("it loads");
    assert_eq!(theme.name, "Night Owl");
    assert!(import().is_err(), "a second import needs --force");
}
