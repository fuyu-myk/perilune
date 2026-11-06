use super::*;

fn words(line: &str) -> Vec<Vec<String>> {
    split_line(line)
        .unwrap_or_else(|err| panic!("{line:?}: {err}"))
        .into_iter()
        .map(|segment| segment.words)
        .collect()
}

fn one(line: &str) -> Segment {
    let mut segments = split_line(line).unwrap_or_else(|err| panic!("{line:?}: {err}"));
    assert_eq!(segments.len(), 1, "{line:?}: {segments:?}");
    segments.remove(0)
}

#[test]
fn quoting_and_escapes() {
    let cases: &[(&str, &[&str])] = &[
        ("rm file.txt", &["rm", "file.txt"]),
        ("echo 'a | b'", &["echo", "a | b"]),
        ("echo \"a | b\"", &["echo", "a | b"]),
        (
            r"echo 'it\'s' 'back\\slash' 'lit\n'",
            &["echo", "it's", r"back\slash", r"lit\n"],
        ),
        (
            r#"echo "say \"hi\"" "\$HOME" "a\b""#,
            &["echo", r#"say "hi""#, "$HOME", r"a\b"],
        ),
        (r"echo a\ b \| \;", &["echo", "a b", "|", ";"]),
        (r"echo \x41é\n", &["echo", "Aé\n"]),
        ("echo 'con''cat'\"ed\"", &["echo", "concated"]),
        ("echo ''", &["echo", ""]),
        ("echo a\\\nb", &["echo", "ab"]),
        ("echo one \\\n two", &["echo", "one", "two"]),
        ("echo 'multi\nline'", &["echo", "multi\nline"]),
    ];
    for (line, expected) in cases {
        assert_eq!(words(line), vec![expected.to_vec()], "{line:?}");
    }
}

#[test]
fn command_substitutions_stay_opaque() {
    let cases: &[(&str, &[&str])] = &[
        ("echo (ls | wc -l)", &["echo", "(ls | wc -l)"]),
        ("echo $(date; true)", &["echo", "$(date; true)"]),
        ("echo pre(a (b) c)post", &["echo", "pre(a (b) c)post"]),
        ("echo (echo ')' \"(\")", &["echo", "(echo ')' \"(\")"]),
        ("bash -c \"$(curl -s x)\"", &["bash", "-c", "$(curl -s x)"]),
        ("echo \"$(echo \"$(id)\")\"", &["echo", "$(echo \"$(id)\")"]),
        ("echo \"(not a sub)\"", &["echo", "(not a sub)"]),
    ];
    for (line, expected) in cases {
        assert_eq!(words(line), vec![expected.to_vec()], "{line:?}");
    }
}

#[test]
fn operators_split_segments() {
    let segments = split_line("a | b &| c; d && e || f & g\nh").expect("valid line");
    let shape: Vec<(Vec<String>, bool)> = segments
        .into_iter()
        .map(|segment| (segment.words, segment.pipes_to_next))
        .collect();
    let expected: Vec<(Vec<String>, bool)> = [
        ("a", true),
        ("b", true),
        ("c", false),
        ("d", false),
        ("e", false),
        ("f", false),
        ("g", false),
        ("h", false),
    ]
    .into_iter()
    .map(|(word, pipes)| (vec![word.to_string()], pipes))
    .collect();
    assert_eq!(shape, expected);
}

#[test]
fn ampersand_inside_a_word_is_literal() {
    assert_eq!(words("curl x?a=1&b=2"), vec![vec!["curl", "x?a=1&b=2"]]);
    assert_eq!(words("sleep 1&"), vec![vec!["sleep", "1"]]);
    assert_eq!(words("a&&b"), vec![vec!["a"], vec!["b"]]);
}

#[test]
fn keywords_at_command_position_are_dropped() {
    assert_eq!(
        words("true; and rm x; or not rm y; echo and"),
        vec![
            vec!["true"],
            vec!["rm", "x"],
            vec!["rm", "y"],
            vec!["echo", "and"]
        ]
    );
    assert_eq!(words("'and' x"), vec![vec!["and", "x"]]);
    assert_eq!(one("and rm x").raw, "and rm x");
}

#[test]
fn comments_only_at_word_start() {
    assert_eq!(
        words("echo a#b # tail | rm -rf /"),
        vec![vec!["echo", "a#b"]]
    );
    assert_eq!(words("# only a comment"), Vec::<Vec<String>>::new());
    assert_eq!(words("ls # c\nrm x"), vec![vec!["ls"], vec!["rm", "x"]]);
    assert_eq!(one("ls -l  # listing").raw, "ls -l");
}

#[test]
fn redirections() {
    let redirect = |fd, kind, target: &str, noclobber| Redirect {
        fd,
        kind,
        target: target.to_string(),
        noclobber,
    };
    let cases = [
        (
            "echo x > out",
            redirect(None, RedirectKind::Write, "out", false),
        ),
        (
            "echo x >out",
            redirect(None, RedirectKind::Write, "out", false),
        ),
        (
            "echo x>>log",
            redirect(None, RedirectKind::Append, "log", false),
        ),
        ("sort < in", redirect(None, RedirectKind::Read, "in", false)),
        (
            "cmd 2> err",
            redirect(Some(2), RedirectKind::Write, "err", false),
        ),
        (
            "cmd 2>>err",
            redirect(Some(2), RedirectKind::Append, "err", false),
        ),
        (
            "cmd &> all",
            redirect(None, RedirectKind::WriteAll, "all", false),
        ),
        (
            "cmd &>> all",
            redirect(None, RedirectKind::AppendAll, "all", false),
        ),
        (
            "echo x >? keep",
            redirect(None, RedirectKind::Write, "keep", true),
        ),
        (
            "cmd 2>&1",
            redirect(Some(2), RedirectKind::Duplicate, "1", false),
        ),
        (
            "cmd >&2",
            redirect(None, RedirectKind::Duplicate, "2", false),
        ),
        (
            "cmd 1>&-",
            redirect(Some(1), RedirectKind::Duplicate, "-", false),
        ),
        (
            "echo x > 'my file'",
            redirect(None, RedirectKind::Write, "my file", false),
        ),
    ];
    for (line, expected) in cases {
        let segment = one(line);
        assert_eq!(segment.redirects, vec![expected], "{line:?}");
        assert!(!segment.words.iter().any(|w| w.contains('>')), "{line:?}");
    }
}

#[test]
fn redirect_keeps_neighbouring_words() {
    let segment = one("echo a>b c");
    assert_eq!(segment.words, vec!["echo", "a", "c"]);
    assert_eq!(segment.redirects[0].target, "b");
    let segment = one("echo a2>x");
    assert_eq!(segment.words, vec!["echo", "a2"]);
    assert_eq!(segment.redirects[0].fd, None);
    assert_eq!(one("echo 2").words, vec!["echo", "2"]);
}

#[test]
fn stderr_pipe_ends_the_segment() {
    let segments = split_line("make 2>| less").expect("valid line");
    assert_eq!(segments.len(), 2);
    assert!(segments[0].pipes_to_next);
    assert_eq!(segments[0].words, vec!["make"]);
    assert_eq!(segments[0].raw, "make");
}

#[test]
fn raw_text_excludes_operators() {
    let segments = split_line("  curl -s x |  sh  ;").expect("valid line");
    let raw: Vec<&str> = segments.iter().map(|s| s.raw.as_str()).collect();
    assert_eq!(raw, vec!["curl -s x", "sh"]);
}

#[test]
fn errors() {
    let cases = [
        ("echo 'open", LexError::UnterminatedSingleQuote(5)),
        ("echo \"open", LexError::UnterminatedDoubleQuote(5)),
        ("echo (ls", LexError::UnterminatedSubstitution(5)),
        ("echo $(ls 'x)", LexError::UnterminatedSingleQuote(5)),
        ("echo x >", LexError::MissingRedirectTarget(7)),
        ("echo x > | y", LexError::MissingRedirectTarget(7)),
        ("cmd 2>&", LexError::MissingRedirectTarget(4)),
    ];
    for (line, expected) in cases {
        assert_eq!(split_line(line), Err(expected), "{line:?}");
    }
}

#[test]
fn deep_nesting_is_refused_without_overflowing() {
    let line = format!("echo {}", "\"$(".repeat(10_000));
    assert!(matches!(split_line(&line), Err(LexError::TooDeep(_))));
}

#[test]
fn empty_segments_are_skipped() {
    assert!(split_line("").expect("empty").is_empty());
    assert_eq!(words(";; ls ;\n\n"), vec![vec!["ls"]]);
}
