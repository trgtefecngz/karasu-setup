//! Installs, updates, repairs and removes a Karasu app. It knows no app by name: what belongs to
//! an app comes from its [`definition::Definition`], packed together with its files.
//!
//! All of this runs with administrator rights. The rules it keeps:
//! - Folders come from Windows, never from the command line, the environment or the registry.
//! - Only names the definition lists are deleted. Links are never followed.
//! - No script is ever started, and no program of the app but the one the user asks for on the
//!   finished page (`open`), and only where the definition says so.
//! - A new version is complete on the disk before the old one is touched, and a journal says how
//!   to go back (or to the end) when the work was cut short.

pub mod autostart;
pub mod definition;
pub mod files;
pub mod install;
pub mod journal;
pub mod open;
pub mod package;
pub mod places;
pub mod remove;
pub mod secure;
pub mod system;
pub mod version;

use std::path::{Path, PathBuf};

/// Why the work ended without a result. Unless it is `Unfinished`, everything is as it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// The app is open. The user has to close it.
    AppOpen,
    /// Another setup is at work.
    Busy,
    Newer { installed: String },
    NotInstalled,
    /// The setup file itself is not whole.
    Damaged(String),
    /// A link, or a file where a folder should be, in our place.
    Link(PathBuf),
    /// Programs without administrator rights could have written to this folder.
    Untrusted(PathBuf),
    Failed { what: String, why: String },
    /// An earlier or this work is still halfway; the next start tries again.
    Unfinished { what: String, why: String },
}

pub type Result<T> = std::result::Result<T, Stop>;

pub(crate) fn failed(what: impl Into<String>, why: impl std::fmt::Display) -> Stop {
    Stop::Failed { what: what.into(), why: why.to_string() }
}

pub(crate) fn on(path: &Path, what: &str) -> impl FnOnce(std::io::Error) -> Stop {
    let what = format!("{what} {}", path.display());
    move |e| failed(what, e)
}

/// Something the user should know about although the work is done.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// Not one of our files; it was left where it is.
    Unknown(PathBuf),
    /// Windows deletes it at the next restart.
    AtRestart(PathBuf),
    InUse(PathBuf),
    /// A folder with the name of ours that others could have made or written to. It was left
    /// alone with all that is in it.
    Foreign(PathBuf),
    /// Could not be deleted for another reason.
    Stays(PathBuf),
    /// The app starts with Windows as before, but still in its old version.
    StartsOld,
    /// The app does not start with Windows any more.
    StartLost,
    /// Removed, but Windows did not say what the task of this name does, also when asked again. An
    /// administrator can read the one the app makes, so it is most likely not ours. If it is, it
    /// only fails to start a program that is gone.
    TaskUnread(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    pub notes: Vec<Note>,
    /// Settings were there and were kept.
    pub kept: bool,
    /// The removal has to be tried again; the entry in Windows' list is still there.
    pub partial: bool,
    /// Files of the app itself wait for a restart (the setup's own file does not count).
    pub restart: bool,
}

impl Outcome {
    /// Is everything done, so that no earlier version can still run or start? Only then is the new
    /// one offered to be opened.
    pub fn whole(&self, places: &places::Places) -> bool {
        let setup = places.setup();
        !self.partial
            && !self.restart
            && self.notes.iter().all(|n| match n {
                Note::Unknown(_) => true,
                // Left over from a setup of ours, not from the app.
                Note::AtRestart(p) | Note::Stays(p) => p.starts_with(&setup),
                Note::InUse(_) | Note::Foreign(_) | Note::StartsOld | Note::StartLost | Note::TaskUnread(_) => false,
            })
    }
}

/// What surrounds the work: where it happens and what a test wants to go wrong.
pub struct Job<'a> {
    pub places: &'a places::Places,
    pub system: &'a dyn system::System,
    /// Called before every step that changes something. A test fails or panics here.
    pub before: &'a dyn Fn(&str) -> std::io::Result<()>,
}

impl Job<'_> {
    pub(crate) fn step(&self, name: &str) -> Result<()> {
        (self.before)(name).map_err(|e| failed(name, e))
    }
}
