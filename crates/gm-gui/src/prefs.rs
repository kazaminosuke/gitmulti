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

/// Where the colours come from. It has nothing to do with light and dark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(try_from = "String", into = "String")]
pub enum Accent {
    /// The colour of GitMulti.
    #[default]
    Own,
    /// The accent colour of the desktop, if it has one.
    System,
    /// Red, green and blue.
    Seed(u32),
}

impl From<Accent> for String {
    fn from(a: Accent) -> Self {
        match a {
            Accent::Own => "default".into(),
            Accent::System => "system".into(),
            Accent::Seed(c) => format!("#{c:06x}"),
        }
    }
}

impl TryFrom<String> for Accent {
    type Error = String;
    fn try_from(s: String) -> std::result::Result<Self, String> {
        match s.as_str() {
            "default" => Ok(Self::Own),
            "system" => Ok(Self::System),
            hex => parse_colour(hex)
                .map(Self::Seed)
                .ok_or_else(|| "accent must be default, system or a colour such as #2e6b5e".into()),
        }
    }
}

/// `#2e6b5e`, `2E6B5E` or the short `#abc`.
pub fn parse_colour(typed: &str) -> Option<u32> {
    let hex = typed.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let long: String = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 => hex.to_owned(),
        _ => return None,
    };
    u32::from_str_radix(&long, 16).ok()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Prefs {
    pub version: u32,
    pub theme: Theme,
    pub accent: Accent,
    pub language: Language,
    /// Only older versions wrote this. The command and the window share one list now, which takes
    /// over what stands here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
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
            accent: Accent::default(),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_is_read_as_people_write_it() {
        assert_eq!(parse_colour(" #2E6b5e "), Some(0x2e6b5e));
        assert_eq!(parse_colour("abc"), Some(0xaabbcc));
        for bad in ["", "#", "#12345", "#gggggg", "#+12345", "green", "##aabbcc"] {
            assert_eq!(parse_colour(bad), None, "{bad}");
        }
        for a in [Accent::Own, Accent::System, Accent::Seed(0x00000f)] {
            assert_eq!(Accent::try_from(String::from(a)), Ok(a));
        }
    }
}
