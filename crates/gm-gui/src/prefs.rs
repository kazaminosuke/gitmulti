//! What the window remembers. Accounts, tokens and backup targets stay in the settings of the core.

use gm_core::Result;
use gm_core::config::{self, Versioned};
use gm_core::paths::Paths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Hash, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    System,
    Ja,
    En,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Prefs {
    pub version: u32,
    pub theme: Theme,
    pub language: Language,
    /// Repositories that the window lists.
    pub repositories: Vec<PathBuf>,
    /// The one that was open last.
    pub current: Option<PathBuf>,
    /// The list of first steps was closed.
    pub started: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            version: 1,
            theme: Theme::default(),
            language: Language::default(),
            repositories: vec![],
            current: None,
            started: false,
        }
    }
}

impl Versioned for Prefs {
    fn version(&self) -> u32 {
        self.version
    }
    fn validate(&self) -> Result<()> {
        Ok(())
    }
}

fn file(paths: &Paths) -> PathBuf {
    paths.config.join("gui.toml")
}

pub fn load(paths: &Paths) -> Result<Prefs> {
    config::load(&file(paths))
}

pub fn change(paths: &Paths, f: impl FnOnce(&mut Prefs)) -> Result<Prefs> {
    config::update(&file(paths), |p: &mut Prefs| {
        f(p);
        Ok(p.clone())
    })
}

impl Language {
    pub fn is_japanese(self) -> bool {
        match self {
            Self::Ja => true,
            Self::En => false,
            Self::System => ["LC_ALL", "LC_MESSAGES", "LANG"]
                .iter()
                .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
                .is_some_and(|v| v.starts_with("ja")),
        }
    }
}
