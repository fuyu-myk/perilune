use super::*;

fn text(cells: &[Cell]) -> String {
    cells
        .iter()
        .flat_map(|cell| [cell.own.0, cell.right.0])
        .collect::<String>()
        .trim_end()
        .to_owned()
}

/// Lays out commits given as `(hash, parents)`, returning each row's line and the line
/// under it.
fn laid(commits: &[(&str, &[&str])]) -> Vec<(String, String)> {
    let mut graph = Graph::new();
    commits
        .iter()
        .map(|(hash, parents)| {
            let parents: Vec<String> = parents.iter().map(|parent| (*parent).to_owned()).collect();
            let row = graph.push(hash, &parents);
            (text(&row.cells), text(&row.below))
        })
        .collect()
}

#[test]
fn a_straight_history_stays_in_one_column() {
    assert_eq!(
        laid(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]),
        [
            ("●".into(), "┃".into()),
            ("●".into(), "┃".into()),
            ("●".into(), String::new())
        ]
    );
}

#[test]
fn a_merge_branches_off_and_its_branch_joins_back() {
    let rows = laid(&[("m", &["a", "b"]), ("b", &["r"]), ("a", &["r"]), ("r", &[])]);
    assert_eq!(rows[0], ("●━┓".into(), "┃ ┃".into()), "the merge");
    assert_eq!(rows[1], ("┃ ●".into(), "┃ ┃".into()), "its second parent");
    assert_eq!(rows[2], ("● ┃".into(), "┃ ┃".into()), "its first parent");
    assert_eq!(rows[3], ("●━┛".into(), String::new()), "where both began");
}

#[test]
fn branches_cross_the_lanes_between() {
    let rows = laid(&[
        ("m", &["a", "x"]),
        ("t", &["u"]),
        ("a", &["r"]),
        ("x", &["r"]),
        ("u", &["r"]),
        ("r", &[]),
    ]);
    assert_eq!(rows[1].0, "┃ ┃ ●", "a third lane opens");
    assert_eq!(rows[5].0, "●━┻━┛", "two lanes end in r");
    assert_eq!(rows[5].1, "");
}

#[test]
fn a_branch_crosses_a_lane_it_does_not_touch() {
    let rows = laid(&[
        ("m", &["a", "x"]),
        ("t", &["u"]),
        ("x", &["r"]),
        ("a", &["r"]),
        ("u", &["v"]),
        ("r", &[]),
    ]);
    assert_eq!(rows[5].0, "●━┛ ┃", "r takes in the lane beside it only");
    let rows = laid(&[("t", &["u"]), ("p", &["q"]), ("m", &["a", "u"]), ("a", &[])]);
    assert_eq!(
        rows[2].0, "┣━╋━●",
        "m's second parent is what lane 0 waits for; the line crosses lane 1"
    );
}

#[test]
fn a_merge_of_a_commit_already_wanted_joins_that_lane() {
    let rows = laid(&[("t", &["b"]), ("m", &["a", "b"]), ("a", &["b"]), ("b", &[])]);
    assert_eq!(
        rows[1].0, "┣━●",
        "the merge takes b from the lane already waiting for it"
    );
}

#[test]
fn colours_follow_their_lane() {
    let mut graph = Graph::new();
    let merge = graph.push("m", &["a".into(), "b".into()]);
    let side = graph.push("b", &["r".into()]);
    assert_eq!(side.lane, merge.cells[1].own.1.expect("the new lane"));
    assert_eq!(
        merge.cells[0].right.1,
        Some(merge.lane),
        "the line across is the merge's"
    );
}
