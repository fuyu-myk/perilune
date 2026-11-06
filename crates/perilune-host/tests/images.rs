//! Images printed by a program reach a client that attaches later.

mod support;

use std::path::PathBuf;
use std::time::Duration;

use perilune_client::{SpawnOptions, spawn_host};
use perilune_proto::WinSize;
use support::{COLUMNS, ROWS, VirtualTerminal, sandbox};

#[test]
fn an_image_printed_while_detached_arrives_with_the_snapshot() {
    let (_root, paths) = sandbox();
    let mut options = SpawnOptions::new(WinSize {
        cols: COLUMNS,
        rows: ROWS,
        pixel_width: COLUMNS * 10,
        pixel_height: ROWS * 20,
    });
    let white_2x2 = "/////////////////////w==";
    let script = format!(
        "printf '\\033_Ga=T,f=32,s=2,v=2,c=3,r=2;{white_2x2}\\033\\\\'; echo done; sleep 30"
    );
    options.command = vec!["/bin/sh".into(), "-c".into(), script.into()];
    options.login = false;
    options.cwd = Some(PathBuf::from("/"));
    options.host_binary = Some(env!("CARGO_BIN_EXE_perilune-host").into());
    let id = spawn_host(&paths, &options).unwrap();
    std::thread::sleep(Duration::from_millis(500));

    let mut terminal = VirtualTerminal::attach(&paths, id);
    terminal.wait_for("done");
    let images = terminal.images();
    assert_eq!(images.len(), 1, "{images:?}");
    assert_eq!(images[0].1, 6, "three columns by two rows of placeholders");
}
