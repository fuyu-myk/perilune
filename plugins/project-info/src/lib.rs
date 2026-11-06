//! Perilune plugin that shows the name and version of the project in the current directory.

mod project;

use std::path::Path;

use crate::project::Project;

wit_bindgen::generate!({
    path: "../../crates/perilune-plugin/wit",
    world: "plugin",
});

struct ProjectInfo;

impl Guest for ProjectInfo {
    fn describe() -> Description {
        Description {
            segments: vec!["project".into()],
            commands: vec!["describe".into()],
            hooks: Vec::new(),
        }
    }

    fn segment(name: String, request: SegmentRequest) -> Option<Vec<Styled>> {
        if name != "project" {
            return None;
        }
        let project = Project::find(Path::new(&request.cwd))?;
        let mut pieces = vec![Styled {
            text: project.name,
            style: Some("accent".into()),
        }];
        if let Some(version) = project.version {
            pieces.push(Styled {
                text: format!(" v{version}"),
                style: Some("muted".into()),
            });
        }
        Some(pieces)
    }

    fn command(name: String, request: CommandRequest) -> CommandOutput {
        if name != "describe" {
            return failure(format!("unknown command {name}\n"));
        }
        match Project::find(Path::new(&request.cwd)) {
            Some(project) => CommandOutput {
                stdout: format!(
                    "{} {} (from {})\n",
                    project.name,
                    project.version.as_deref().unwrap_or("without a version"),
                    project.source
                ),
                stderr: String::new(),
                status: 0,
            },
            None => failure(format!(
                "no Cargo.toml package or package.json in {}\n",
                request.cwd
            )),
        }
    }

    fn hook(_event: HookEvent) {}
}

fn failure(stderr: String) -> CommandOutput {
    CommandOutput {
        stdout: String::new(),
        stderr,
        status: 1,
    }
}

export!(ProjectInfo);
