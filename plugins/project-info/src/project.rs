use std::fs;
use std::path::Path;

pub struct Project {
    pub name: String,
    pub version: Option<String>,
    pub source: &'static str,
}

impl Project {
    /// The package described by `Cargo.toml` in `dir`, or failing that `package.json`.
    pub fn find(dir: &Path) -> Option<Project> {
        from_cargo(dir).or_else(|| from_package_json(dir))
    }
}

fn from_cargo(dir: &Path) -> Option<Project> {
    let text = fs::read_to_string(dir.join("Cargo.toml")).ok()?;
    let manifest: toml::Table = text.parse().ok()?;
    let package = manifest.get("package")?.as_table()?;
    Some(Project {
        name: package.get("name")?.as_str()?.to_owned(),
        version: package
            .get("version")
            .and_then(toml::Value::as_str)
            .map(str::to_owned),
        source: "Cargo.toml",
    })
}

fn from_package_json(dir: &Path) -> Option<Project> {
    let text = fs::read_to_string(dir.join("package.json")).ok()?;
    let package: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(Project {
        name: package.get("name")?.as_str()?.to_owned(),
        version: package
            .get("version")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        source: "package.json",
    })
}
