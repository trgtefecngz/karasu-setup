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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Journal {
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
}

impl Journal {
    pub fn save(&self, work: &Path) -> Result<()> {
        let path = work.join(NAME);
        let text = serde_json::to_vec(self).map_err(|e| crate::failed("write the journal", e))?;
        files::replace(&path, &text).map_err(on(&path, "write"))
    }

    pub fn load(work: &Path) -> Result<Option<Journal>> {
        let path = work.join(NAME);
        let text = match std::fs::read(&path) {
            Ok(t) => t,
            Err(e) if files::missing(&e) => return Ok(None),
            Err(e) => return Err(on(&path, "read")(e)),
        };
        let unfinished = |why: String| Stop::Unfinished { what: "read the journal".into(), why };
        let j: Journal = serde_json::from_slice(&text).map_err(|e| unfinished(e.to_string()))?;
        j.new.check().map_err(unfinished)?;
        j.old.as_ref().map_or(Ok(()), Manifest::check).map_err(unfinished)?;
        let hex = |s: &str| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit());
        hex(&j.mark).then_some(Some(j)).ok_or_else(|| unfinished("mark".into()))
    }

    pub fn folder(&self, work: &Path, what: &str) -> std::path::PathBuf {
        work.join(format!("{what}-{}", self.mark))
    }
}
