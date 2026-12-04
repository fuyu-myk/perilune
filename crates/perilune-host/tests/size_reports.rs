//! Programs that set mode 2048 hear the session's size in band: at once, and whenever the
//! size changes, until they reset it.

use perilune_proto::{ClientMessage, HostMessage, WinSize};

mod watching;

use watching::*;

/// Prints each size report it reads as `report=…;`, resets the mode on `o`, and on `z`
/// prints whatever else it read.
const REPORTS_SIZES: &str = r#"stty -icanon -echo; printf '\033[?2048h'; seen=''
while IFS= read -r -n 1 ch; do
    case $ch in
        t) printf 'report=%s;\n' "$seen"; seen='' ;;
        o) printf '\033[?2048loff;\n' ;;
        z) printf 'after=%s;\n' "$seen"; seen='' ;;
        $'\033') ;;
        *) seen="$seen$ch" ;;
    esac
done"#;

#[test]
fn a_program_that_asks_hears_its_size_at_once_and_on_each_resize_until_it_stops() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/bash", "--norc", "--noprofile", "-c", REPORTS_SIZES]);
    let viewer = sandbox.viewer(id, "peri view");
    let first = sandbox.size_of(id);
    viewer.read_until(&format!("report=[48;{};{};", first.rows, first.cols));

    let owner = sandbox.owner(id);
    owner.send(&ClientMessage::Resize(WinSize {
        cols: 100,
        rows: 30,
        pixel_width: 800,
        pixel_height: 600,
    }));
    viewer.read_until("report=[48;30;100;600;800;");

    sandbox.type_in(id, b"o");
    viewer.read_until("off;");
    owner.send(&ClientMessage::Resize(WinSize::cells(90, 20)));
    owner.send(&ClientMessage::QueryViewers);
    owner.viewers(|_| true);
    sandbox.type_in(id, b"z");
    viewer.read_until("after=;");
}

/// Asks DECRQM for mode 2048, after `go`, and prints the reply as `mode=…;`.
const ASKS_ABOUT_2048: &str = r#"stty -icanon -echo; IFS= read -r line; printf '\033[?2048$p'; seen=''
while IFS= read -r -n 1 ch; do
    case $ch in
        y) printf 'mode=%s;\n' "$seen"; seen='' ;;
        $'\033') ;;
        *) seen="$seen$ch" ;;
    esac
done"#;

#[test]
fn the_host_answers_for_mode_2048_where_the_window_said_it_did_not_know() {
    let mut sandbox = Sandbox::new();
    let id = sandbox.spawn(&["/bin/bash", "--norc", "--noprofile", "-c", ASKS_ABOUT_2048]);
    let owner = sandbox.owner(id);
    let viewer = sandbox.viewer(id, "peri view");
    sandbox.type_in(id, b"go\n");
    owner.wait_for("the query", |message| match message {
        HostMessage::Output(bytes) => bytes.windows(6).any(|w| w == b"2048$p").then_some(()),
        _ => None,
    });
    owner.send(&ClientMessage::Reply(b"\x1b[?2048;0$y".to_vec()));
    viewer.read_until("mode=[?2048;2$;");
}
