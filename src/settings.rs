//! Which columns are shown and how rows are sorted.

use std::{fs, path::PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::columns::Column;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Order {
    #[default]
    Ascending,
    Descending,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Hidden rather than shown, so columns added later start out visible.
    hidden: Vec<Column>,
    pub sort: Column,
    pub order: Order,
    /// The fire in the background.
    pub fire: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hidden: Vec::new(),
            sort: Column::Status,
            order: Order::Ascending,
            fire: true,
        }
    }
}

impl Settings {
    pub fn shows(&self, column: Column) -> bool {
        !self.hidden.contains(&column)
    }

    pub fn visible(&self) -> Vec<Column> {
        Column::ALL.into_iter().filter(|c| self.shows(*c)).collect()
    }

    /// Shows or hides a column; false if it is the last one showing.
    pub fn toggle(&mut self, column: Column) -> bool {
        if !self.shows(column) {
            self.hidden.retain(|c| *c != column);
        } else if self.visible().len() > 1 {
            self.hidden.push(column);
        } else {
            return false;
        }
        true
    }

    /// Defaults if there's no usable file.
    pub fn load() -> Self {
        path()
            .and_then(|path| fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::parse(&text))
    }

    fn parse(text: &str) -> Self {
        let mut settings: Self = serde_json::from_str(text).unwrap_or_default();
        if settings.visible().is_empty() {
            settings.hidden.clear();
        }
        settings
    }

    pub fn save(&self) -> Result<()> {
        let path = path().context("no folder for settings")?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("could not write {}", path.display()))
    }
}

fn path() -> Option<PathBuf> {
    Some(
        dirs::config_dir()?
            .join("claude-agent-tui")
            .join("settings.json"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip() {
        let mut settings = Settings {
            sort: Column::Cpu,
            order: Order::Descending,
            fire: false,
            ..Settings::default()
        };
        settings.toggle(Column::Model);
        let text = serde_json::to_string(&settings).unwrap();
        assert_eq!(Settings::parse(&text), settings);
        assert!(!settings.shows(Column::Model));
    }

    #[test]
    fn broken_or_partial_files_fall_back_to_defaults() {
        assert!(Settings::parse("{}").fire);
        for text in ["", "{oops", r#"{"sort":"no-such-column"}"#, "{}"] {
            assert_eq!(Settings::parse(text), Settings::default(), "{text}");
        }
        let all = serde_json::to_string(&Column::ALL).unwrap();
        let none_showing = Settings::parse(&format!(r#"{{"hidden":{all}}}"#));
        assert_eq!(none_showing.visible().len(), Column::ALL.len());
    }

    #[test]
    fn the_last_column_cannot_be_hidden() {
        let mut settings = Settings::default();
        for column in Column::ALL {
            settings.toggle(column);
        }
        assert_eq!(settings.visible(), [Column::Memory]);
        assert!(!settings.toggle(Column::Memory));
        assert!(settings.toggle(Column::Name));
        assert_eq!(settings.visible(), [Column::Name, Column::Memory]);
    }
}
