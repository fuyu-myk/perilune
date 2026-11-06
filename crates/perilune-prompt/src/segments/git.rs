use perilune_config::{GitSegment, Roles, Style};
use perilune_safety::text::strip;

use crate::color::StyledText;
use crate::git::{GitInfo, Head};

pub(super) fn render(
    info: Option<&GitInfo>,
    config: &GitSegment,
    roles: &Roles,
) -> Vec<StyledText> {
    let Some(info) = info else {
        return Vec::new();
    };
    let label = match &info.head {
        Head::Branch(name) | Head::Unborn(name) => strip(name),
        Head::Detached(sha) => format!("({})", strip(sha)),
    };
    let mut pieces = vec![StyledText::new(
        format!("{}{label}", config.symbol),
        roles.git_branch,
    )];
    let mut push_count = |shown: bool, count: usize, symbol: &str, style: Style| {
        if shown && count > 0 {
            pieces.push(StyledText::plain(" "));
            pieces.push(StyledText::new(format!("{symbol}{count}"), style));
        }
    };
    let (counts, tracking) = (config.show_counts, config.show_ahead_behind);
    push_count(counts, info.staged, &config.staged_symbol, roles.git_staged);
    push_count(
        counts,
        info.modified,
        &config.modified_symbol,
        roles.git_modified,
    );
    push_count(
        counts,
        info.untracked,
        &config.untracked_symbol,
        roles.git_untracked,
    );
    push_count(
        counts,
        info.conflicted,
        &config.conflict_symbol,
        roles.git_conflict,
    );
    push_count(
        tracking,
        info.ahead,
        &config.ahead_symbol,
        roles.git_ahead_behind,
    );
    push_count(
        tracking,
        info.behind,
        &config.behind_symbol,
        roles.git_ahead_behind,
    );
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(head: Head) -> GitInfo {
        GitInfo {
            staged: 2,
            modified: 1,
            untracked: 3,
            conflicted: 1,
            ahead: 1,
            behind: 2,
            complete: true,
            ..GitInfo::head_only(head)
        }
    }

    fn show(info: Option<&GitInfo>, config: &GitSegment) -> String {
        render(info, config, &Roles::default())
            .into_iter()
            .map(|piece| piece.text)
            .collect()
    }

    #[test]
    fn counts_follow_the_branch_in_their_own_styles() {
        let config = GitSegment::default();
        let full = info(Head::Branch("main".into()));
        assert_eq!(show(Some(&full), &config), "main +2 !1 ?3 =1 ⇡1 ⇣2");
        let roles = Roles::default();
        let pieces = render(Some(&full), &config, &roles);
        assert_eq!(pieces[0].style, roles.git_branch);
        assert_eq!(pieces[2], StyledText::new("+2", roles.git_staged));
        assert_eq!(pieces[4], StyledText::new("!1", roles.git_modified));
        assert_eq!(pieces[8], StyledText::new("=1", roles.git_conflict));
    }

    #[test]
    fn head_only_info_shows_just_the_branch() {
        let config = GitSegment::default();
        let head = GitInfo::head_only(Head::Unborn("trunk".into()));
        assert_eq!(show(Some(&head), &config), "trunk");
        let detached = GitInfo::head_only(Head::Detached("1a2b3c4".into()));
        assert_eq!(show(Some(&detached), &config), "(1a2b3c4)");
        assert_eq!(show(None, &config), "");
    }

    #[test]
    fn switches_and_symbols_apply() {
        let config = GitSegment {
            symbol: " ".into(),
            show_counts: false,
            ahead_symbol: "↑".into(),
            ..GitSegment::default()
        };
        let full = info(Head::Branch("dev".into()));
        assert_eq!(show(Some(&full), &config), " dev ↑1 ⇣2");
    }

    #[test]
    fn hostile_branch_names_are_stripped() {
        let config = GitSegment::default();
        let hostile = GitInfo::head_only(Head::Branch("x\x1b]52;c;ZXZpbA==\x07y".into()));
        assert_eq!(show(Some(&hostile), &config), "xy");
    }
}
