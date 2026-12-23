//! What the pages and the silent commands have in common.

use crate::source::{self, Source};
use karasu_setup_core::install::{self, install, repair, State};
use karasu_setup_core::package::{Manifest, Package};
use karasu_setup_core::places::Places;
use karasu_setup_core::remove::{has_settings, remove};
use karasu_setup_core::system::System;
use karasu_setup_core::{version, Job, Outcome, Stop};
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    Install,
    /// Install, but only when this very version is there.
    Repair,
    Remove { keep: bool },
}

/// Exit codes. They are part of the contract with other programs and never change their meaning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Code {
    Done = 0,
    Arguments = 2,
    Cancelled = 10,
    AppOpen = 11,
    Newer = 12,
    Partial = 13,
    Refused = 14,
    Damaged = 15,
    Failed = 16,
    Busy = 17,
    NotInstalled = 18,
    Unfinished = 19,
    /// Windows' own number for "done, but restart".
    Restart = 3010,
}

pub fn code(done: Result<&Outcome, &Stop>) -> Code {
    match done {
        Ok(o) if o.partial => Code::Partial,
        Ok(o) if o.restart => Code::Restart,
        Ok(_) => Code::Done,
        Err(Stop::AppOpen) => Code::AppOpen,
        Err(Stop::Busy) => Code::Busy,
        Err(Stop::Newer { .. }) => Code::Newer,
        Err(Stop::NotInstalled) => Code::NotInstalled,
        Err(Stop::Damaged(_)) => Code::Damaged,
        Err(Stop::Link(_) | Stop::Untrusted(_)) => Code::Refused,
        Err(Stop::Failed { .. }) => Code::Failed,
        Err(Stop::Unfinished { .. }) => Code::Unfinished,
    }
}

/// One line of JSON for whoever started this silently.
pub fn tell(done: Result<&Outcome, &Stop>, app: &str) -> Code {
    use std::io::Write;
    let code = code(done);
    let notes: Vec<String> = done.map_or_else(
        |s| vec![crate::words::stop(s, app).1],
        |o| o.notes.iter().map(crate::words::note).collect(),
    );
    let line = serde_json::json!({ "format": 1, "code": code as i32, "notes": notes });
    // There may be nobody to read it.
    let _ = writeln!(std::io::stdout(), "{line}");
    code
}

pub struct Setup {
    pub places: Places,
    system: Box<dyn System + Send + Sync>,
    source: Source,
    pub manifest: Manifest,
}

/// What the first page offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    Install,
    Update { from: String },
    Repair,
    Newer { installed: String },
}

impl Setup {
    pub fn open() -> Result<Setup, Stop> {
        #[cfg(feature = "trial")]
        let failed = |e: std::io::Error| Stop::Failed { what: "find Windows' folders".into(), why: e.to_string() };
        #[cfg(not(feature = "trial"))]
        let (places, system) = {
            use karasu_setup_core::system::{Registry, Windows};
            (Places::real(), Box::new(Windows(Registry::real())))
        };
        #[cfg(feature = "trial")]
        let (places, system) = {
            let root = source::trial_root().ok_or(Stop::Damaged("no folder".into()))?;
            let system = karasu_setup_core::system::Pretend::new(&root.join("Windows")).map_err(failed)?;
            (Places::below(&root).map_err(failed)?, Box::new(system))
        };
        let source = source::find(&places)?;
        let manifest = Package::open(&source.package)?.manifest;
        Ok(Setup { places, system, source, manifest })
    }

    fn job(&self) -> Job<'_> {
        Job { places: &self.places, system: &*self.system, before: &|_| Ok(()) }
    }

    fn id(&self) -> &str {
        &self.manifest.definition.id
    }

    pub fn state(&self) -> Result<Option<State>, Stop> {
        install::state(&self.job(), self.id())
    }

    pub fn offer(&self) -> Result<Offer, Stop> {
        let state = match self.state() {
            Ok(Some(s)) => s,
            // The installed copy itself, without its list.
            Ok(None) if self.source.setup.is_none() => return Ok(Offer::Repair),
            Ok(None) => return Ok(Offer::Install),
            Err(Stop::Newer { installed }) => return Ok(Offer::Newer { installed }),
            Err(e) => return Err(e),
        };
        Ok(match version::compare(&state.version, &self.manifest.definition.version) {
            Some(Ordering::Less) => Offer::Update { from: state.version },
            Some(Ordering::Greater) => Offer::Newer { installed: state.version },
            _ => Offer::Repair,
        })
    }

    pub fn has_settings(&self) -> bool {
        has_settings(&self.job(), &self.manifest)
    }

    pub fn app_is_open(&self) -> bool {
        install::app_is_open(&self.job(), &self.manifest)
    }

    pub fn run(&self, task: Task) -> Result<Outcome, Stop> {
        let source = install::Source { package: &self.source.package, setup: self.source.setup.as_deref() };
        match task {
            Task::Install => install(&self.job(), &source),
            Task::Repair => repair(&self.job(), &source),
            Task::Remove { keep } => {
                let package = Package::open(&self.source.package)?;
                remove(&self.job(), self.id(), Some(&package), keep)
            }
        }
    }
}
