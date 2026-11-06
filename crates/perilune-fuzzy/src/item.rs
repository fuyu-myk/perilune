use std::path::PathBuf;

/// One pickable entry: what the list shows, what the picker returns, and what to preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub display: String,
    pub value: String,
    pub preview: Preview,
}

impl Item {
    pub fn new(display: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            value: value.into(),
            preview: Preview::None,
        }
    }

    pub fn with_preview(self, preview: Preview) -> Self {
        Self { preview, ..self }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    None,
    File(PathBuf),
    Directory(PathBuf),
    Text(String),
}
