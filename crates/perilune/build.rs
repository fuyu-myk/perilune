//! Embeds the files sidebar's icons: a table of every SVG in assets/icons by name. A
//! Windows executable also gets the app icon.

use std::fmt::Write as _;
use std::path::Path;

const WINDOWS_ICON: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/icons/windows/perilune.ico"
);

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("assets/icons exists")
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            name.strip_suffix(".svg").map(str::to_owned)
        })
        .collect();
    names.sort();
    let mut table = String::from("pub static ICONS: &[(&str, &[u8])] = &[\n");
    for name in names {
        let path = dir.join(format!("{name}.svg"));
        writeln!(
            table,
            "    ({name:?}, include_bytes!({:?})),",
            path.display().to_string()
        )
        .expect("writing to a String");
    }
    table.push_str("];\n");
    let out = Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("icons.rs");
    std::fs::write(out, table).expect("writing the icon table");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed={WINDOWS_ICON}");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon(WINDOWS_ICON);
        resource.compile().expect("embedding the Windows icon");
    }
}
