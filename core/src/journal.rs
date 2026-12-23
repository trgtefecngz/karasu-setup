//! What an installation is about to do, written before it does it. Whoever finds one that is not
//! committed goes back; a committed one is brought to its end.

use crate::package::Manifest;
use crate::system::Values;
use crate::{files, on, Result, Stop};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const NAME: &str = "journal.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// Only new files in the work folder.
    Staging,
    /// Something of the old version may have been changed.
    Swapping,
    Committed,
}

/// More only together with a change that an older setup must not touch.
pub const FORMAT: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Journal {
    pub format: u32,
    pub phase: Phase,
    pub new: Manifest,
    pub old: Option<Manifest>,
    pub had_app: bool,
    pub had_own: bool,
    /// The installed setup is exchanged too.
    pub own: bool,
    /// Folder names in the work folder: `app-new-…` and so on.
    pub mark: String,
    pub registry: Option<Values>,
    pub shortcut: Option<Vec<u8>>,
    /// "Start with Windows" is being turned to the new version: whose it is.
    pub start: Option<String>,
}

pub enum Found {
    Nothing,
    Journal(Box<Journal>),
    /// Not to be understood, for example after damage to the disk.
    Unreadable,
}

impl Journal {
    pub fn save(&self, work: &Path) -> Result<()> {
        let path = work.join(NAME);
        let text = serde_json::to_vec(self).map_err(|e| crate::failed("write the journal", e))?;
        files::replace(&path, &text).map_err(on(&path, "write"))
    }

    pub fn load(work: &Path) -> Result<Found> {
        let path = work.join(NAME);
        let text = match std::fs::read(&path) {
            Ok(t) => t,
            Err(e) if files::missing(&e) => return Ok(Found::Nothing),
            Err(e) => return Err(on(&path, "read")(e)),
        };
        let Ok(any) = serde_json::from_slice::<serde_json::Value>(&text) else {
            return Ok(Found::Unreadable);
        };
        if any["format"].as_u64().is_some_and(|f| f > u64::from(FORMAT)) {
            return Err(Stop::Unfinished {
                what: "read what an earlier setup left".into(),
                why: "a newer setup has to finish its work; start that one".into(),
            });
        }
        let hex = |s: &str| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let good = serde_json::from_value::<Journal>(any).ok().filter(|j| {
            j.new.check().is_ok() && j.old.as_ref().is_none_or(|o| o.check().is_ok()) && hex(&j.mark)
        });
        Ok(good.map_or(Found::Unreadable, |j| Found::Journal(Box::new(j))))
    }

    pub fn folder(&self, work: &Path, what: &str) -> std::path::PathBuf {
        work.join(format!("{what}-{}", self.mark))
    }
}
