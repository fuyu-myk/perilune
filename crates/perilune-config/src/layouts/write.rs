//! Writing a layout back out, and making one from a window the app saved.

use std::fmt::Write;
use std::path::Path;

use perilune_proto::{SessionId, SessionName};

use super::{Child, Direction, Layout, Node, PaneSpec, Split};
use crate::{SavedNode, SavedWindow};

impl Layout {
    /// The layout as the TOML it is read from.
    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        if let Some(cwd) = &self.cwd {
            line(&mut out, format_args!("cwd = {}", quote(cwd)));
        }
        for tab in &self.tabs {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str("[[tab]]\n");
            match tab {
                Node::Pane(pane) => {
                    for (key, value) in fields(pane, None) {
                        line(&mut out, format_args!("{key} = {value}"));
                    }
                }
                Node::Split(split) => {
                    line(&mut out, format_args!("split = {}", direction(split)));
                    out.push_str("panes = [\n");
                    write_children(&mut out, &split.children, 1);
                    out.push_str("]\n");
                }
            }
        }
        out
    }

    /// A layout reopening `window`'s tabs and splits, each pane in its folder under its
    /// session's name, and a remote pane on its host in its folder there. Commands are not
    /// known, so none are recorded.
    pub fn from_saved(
        window: &SavedWindow,
        name_of: impl Fn(SessionId) -> Option<SessionName>,
        home: &Path,
    ) -> Layout {
        let mut convert = Convert {
            name_of,
            home,
            taken: Vec::new(),
        };
        Layout {
            cwd: None,
            tabs: window.tabs.iter().map(|tab| convert.node(tab)).collect(),
        }
    }
}

fn line(out: &mut String, args: std::fmt::Arguments<'_>) {
    out.write_fmt(args)
        .expect("writing to a String cannot fail");
    out.push('\n');
}

fn quote(text: &str) -> String {
    toml::Value::String(text.to_owned()).to_string()
}

fn direction(split: &Split) -> &'static str {
    match split.direction {
        Direction::Right => "\"right\"",
        Direction::Down => "\"down\"",
    }
}

fn size_text(size: Option<u8>) -> Option<String> {
    size.map(|size| quote(&format!("{size}%")))
}

/// A pane's keys in the order the documentation shows them.
fn fields(pane: &PaneSpec, size: Option<u8>) -> Vec<(&'static str, String)> {
    [
        ("name", pane.name.as_ref().map(|name| quote(name.as_str()))),
        ("host", pane.host.as_ref().map(|host| quote(host.as_str()))),
        ("command", pane.command.as_deref().map(quote)),
        ("cwd", pane.cwd.as_deref().map(quote)),
        ("size", size_text(size)),
        ("focus", pane.focus.then(|| "true".to_owned())),
    ]
    .into_iter()
    .filter_map(|(key, value)| Some((key, value?)))
    .collect()
}

fn write_children(out: &mut String, children: &[Child], depth: usize) {
    let indent = "  ".repeat(depth);
    for child in children {
        match &child.node {
            Node::Pane(pane) => {
                let fields: Vec<String> = fields(pane, child.size)
                    .into_iter()
                    .map(|(key, value)| format!("{key} = {value}"))
                    .collect();
                if fields.is_empty() {
                    line(out, format_args!("{indent}{{}},"));
                } else {
                    line(out, format_args!("{indent}{{ {} }},", fields.join(", ")));
                }
            }
            Node::Split(split) => {
                let size = size_text(child.size)
                    .map(|size| format!(", size = {size}"))
                    .unwrap_or_default();
                line(
                    out,
                    format_args!("{indent}{{ split = {}{size}, panes = [", direction(split)),
                );
                write_children(out, &split.children, depth + 1);
                line(out, format_args!("{indent}] }},"));
            }
        }
    }
}

struct Convert<'a, F> {
    name_of: F,
    home: &'a Path,
    /// Names already given, since a layout's must differ while sessions' need not.
    taken: Vec<SessionName>,
}

impl<F: Fn(SessionId) -> Option<SessionName>> Convert<'_, F> {
    fn node(&mut self, saved: &SavedNode) -> Node {
        match saved {
            // Only this machine's names are known, and the home folder here is not there.
            SavedNode::Pane {
                cwd,
                host: Some(host),
                ..
            } => Node::Pane(PaneSpec {
                cwd: cwd.clone().filter(|cwd| cwd.starts_with('/')),
                host: Some(host.clone()),
                ..PaneSpec::default()
            }),
            SavedNode::Pane {
                session,
                cwd,
                host: None,
                viewer,
                ..
            } => {
                // A viewer pane's session is someone else's to bring back.
                let name = session
                    .filter(|_| !viewer)
                    .and_then(&self.name_of)
                    .filter(|name| !self.taken.contains(name));
                if let Some(name) = &name {
                    self.taken.push(name.clone());
                }
                Node::Pane(PaneSpec {
                    cwd: cwd.as_deref().map(|cwd| home_relative(cwd, self.home)),
                    name,
                    ..PaneSpec::default()
                })
            }
            SavedNode::Split { vertical, .. } => {
                let mut parts = Vec::new();
                flatten(saved, *vertical, 1.0, &mut parts);
                let weights: Vec<f32> = parts.iter().map(|(weight, _)| *weight).collect();
                let children = parts
                    .into_iter()
                    .zip(sizes(&weights))
                    .map(|((_, part), size)| Child {
                        size,
                        node: self.node(part),
                    })
                    .collect();
                Node::Split(Split {
                    direction: if *vertical {
                        Direction::Right
                    } else {
                        Direction::Down
                    },
                    children,
                })
            }
        }
    }
}

/// A run of splits along one axis as the parts it divides the space into.
fn flatten<'a>(
    saved: &'a SavedNode,
    vertical: bool,
    weight: f32,
    out: &mut Vec<(f32, &'a SavedNode)>,
) {
    match saved {
        SavedNode::Split {
            vertical: along,
            ratio,
            first,
            second,
        } if *along == vertical => {
            let ratio = ratio.clamp(0.0, 1.0);
            flatten(first, vertical, weight * ratio, out);
            flatten(second, vertical, weight * (1.0 - ratio), out);
        }
        _ => out.push((weight, saved)),
    }
}

/// Whole percentages adding up to 100, or none when the parts are even.
fn sizes(weights: &[f32]) -> Vec<Option<u8>> {
    let even = 1.0 / weights.len() as f32;
    if weights.iter().all(|weight| (weight - even).abs() < 0.01) {
        return vec![None; weights.len()];
    }
    let mut sizes: Vec<i32> = weights
        .iter()
        .map(|weight| ((weight * 100.0).round() as i32).clamp(1, 99))
        .collect();
    let total: i32 = sizes.iter().sum();
    if let Some(largest) = sizes.iter_mut().max() {
        *largest = (*largest + 100 - total).clamp(1, 99);
    }
    sizes
        .into_iter()
        .map(|size| u8::try_from(size).ok())
        .collect()
}

fn home_relative(path: &str, home: &Path) -> String {
    match Path::new(path).strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.to_owned(),
    }
}
