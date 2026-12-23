//! What the pages and the silent commands have in common.

use crate::source::{self, Source};
use karasu_setup_core::install::{self, install, repair, State};
use karasu_setup_core::package::{Manifest, Package};
use karasu_setup_core::places::Places;
use karasu_setup_core::remove::{has_settings, remove};
use karasu_setup_core::system::System;
use karasu_setup_core::{version, Job, Outcome, Stop};
use std::cmp::Ordering;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

/// How often the waiting page looks whether the app is still open.
const LOOK: Duration = Duration::from_millis(400);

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

    fn app_is_open(&self) -> bool {
        install::app_is_open(&self.job(), &self.manifest)
    }

    /// `run`, but an open app is not the end of it: waits until it is closed and goes on by
    /// itself, unless `waiting` is cleared first. `open` is told true when the waiting begins and
    /// false when the work goes on.
    pub fn run_when_closed(&self, task: Task, waiting: &AtomicBool, open: &dyn Fn(bool)) -> Result<Outcome, Stop> {
        loop {
            let done = self.run(task);
            if done != Err(Stop::AppOpen) {
                return done;
            }
            open(true);
            loop {
                // Always a pause first: should the two ever disagree, this does not spin.
                std::thread::sleep(LOOK);
                if !waiting.load(Relaxed) {
                    return done;
                }
                if !self.app_is_open() {
                    break;
                }
            }
            open(false);
        }
    }

    /// May the finished page offer to open the app? Only where the definition says so, and only
    /// after an installation or a repair that is wholly done.
    pub fn offers_open(&self, task: Task, done: &Result<Outcome, Stop>) -> bool {
        self.manifest.definition.open_when_done
            && !matches!(task, Task::Remove { .. })
            && done.as_ref().is_ok_and(|o| o.whole(&self.places))
    }

    pub fn open_app(&self) -> Result<(), Stop> {
        karasu_setup_core::open::open(&self.job(), self.id()).map(|_| ())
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

#[cfg(test)]
mod tests {
    use super::*;
    use karasu_setup_core::definition::{Definition, Folder};
    use karasu_setup_core::package::build;
    use karasu_setup_core::places::join;
    use karasu_setup_core::system::Pretend;
    use std::borrow::Cow;
    use std::cell::{Cell, RefCell};
    use std::fs::{self, File};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use karasu_setup_core::Note;
    use std::path::Path;
    use std::time::Instant;

    fn folder(name: &str, files: &[&str]) -> Folder {
        Folder { folder: name.into(), files: files.iter().map(|s| s.to_string()).collect(), ..Folder::default() }
    }

    fn definition(version: &str, lock: &str) -> Definition {
        Definition {
            id: "karasu-test".into(),
            name: "Karasu Test".into(),
            publisher: "Karasu".into(),
            version: version.into(),
            exe: "karasu-test.exe".into(),
            website: None,
            lock: Some(format!("KarasuTest/{lock}/app.lock")),
            open_when_done: true,
            old_mutex: vec![],
            data: vec![
                folder("KarasuTest", &[]),
                folder("KarasuTest/instance", &["app.lock"]),
                folder("KarasuTest/other", &["app.lock"]),
            ],
            old_program: vec![folder("KarasuTest", &["karasu-test.exe"])],
            autostart: None,
        }
    }

    /// The setup of one version in the folders below `root`.
    fn setup(root: &Path, definition: Definition) -> Setup {
        let exe = format!("app {}", definition.version).into_bytes();
        let package = build(definition, &[("karasu-test.exe".into(), exe)]).unwrap();
        let manifest = Package::open(&package).unwrap().manifest;
        Setup {
            places: Places::below(&root.join("pc")).unwrap(),
            system: Box::new(Pretend::new(&root.join("windows")).unwrap()),
            source: Source { package: Cow::Owned(package), setup: Some(b"setup".to_vec()) },
            manifest,
        }
    }

    fn running_lock(s: &Setup, lock: &str) -> File {
        let path = join(&s.places.program_data, &format!("KarasuTest/{lock}/app.lock"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let f = File::options().read(true).write(true).create(true).truncate(false).share_mode(3).open(path).unwrap();
        f.lock().unwrap();
        f
    }

    /// Runs the task while `held` stands for the open app, which is closed after a while.
    fn close_later<T: Send + 'static>(s: &Setup, task: Task, held: T, close: fn(T)) {
        let after = Duration::from_millis(1300);
        let start = Instant::now();
        let closing = std::thread::spawn(move || {
            std::thread::sleep(after);
            close(held);
        });
        let said = RefCell::new(Vec::new());
        let done = s.run_when_closed(task, &AtomicBool::new(true), &|open| said.borrow_mut().push(open));
        closing.join().unwrap();
        done.unwrap_or_else(|e| panic!("{task:?}: {e:?}"));
        assert!(start.elapsed() >= after, "{task:?} did not wait");
        // Once: the page that waits and the work agree on what "open" means.
        assert_eq!(said.into_inner(), [true, false], "{task:?}");
    }

    const REMOVE: Task = Task::Remove { keep: false };

    #[test]
    fn it_goes_on_by_itself_when_the_app_is_closed() {
        let t = tempfile::tempdir().unwrap();
        let (one, two) = (setup(t.path(), definition("1.0.0", "instance")), setup(t.path(), definition("1.1.0", "instance")));
        let open = |s: &Setup| running_lock(s, "instance");
        close_later(&one, Task::Install, open(&one), drop);
        close_later(&two, Task::Install, open(&two), drop);
        close_later(&two, Task::Repair, open(&two), drop);
        close_later(&two, REMOVE, open(&two), drop);
    }

    #[test]
    fn the_installed_version_says_where_its_lock_is() {
        let t = tempfile::tempdir().unwrap();
        setup(t.path(), definition("1.0.0", "instance")).run(Task::Install).unwrap();
        // The next version keeps its lock elsewhere; the open app is still the old one.
        let two = setup(t.path(), definition("1.1.0", "other"));
        close_later(&two, Task::Install, running_lock(&two, "instance"), drop);
    }

    #[test]
    fn a_removal_waits_for_the_program_of_an_earlier_version() {
        let t = tempfile::tempdir().unwrap();
        let s = setup(t.path(), definition("1.0.0", "instance"));
        s.run(Task::Install).unwrap();
        let old = s.places.program("KarasuTest").join("karasu-test.exe");
        fs::create_dir_all(old.parent().unwrap()).unwrap();
        fs::copy(r"C:\Windows\System32\PING.EXE", &old).unwrap();
        let running = std::process::Command::new(&old)
            .args(["-n", "60", "127.0.0.1"])
            .current_dir(r"C:\Windows\System32")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        close_later(&s, REMOVE, running, |mut p| {
            p.kill().unwrap();
            p.wait().unwrap();
        });
    }

    #[test]
    fn every_work_waits_for_the_signs_of_an_earlier_version() {
        let t = tempfile::tempdir().unwrap();
        let name = format!(r"Global\KarasuTest-window-{}", std::process::id());
        let mut d = definition("1.0.0", "instance");
        d.old_mutex = vec![name.clone()];
        let s = setup(t.path(), d);
        let old = s.places.program("KarasuTest").join("karasu-test.exe");
        let program = || {
            fs::create_dir_all(old.parent().unwrap()).unwrap();
            fs::copy(r"C:\Windows\System32\PING.EXE", &old).unwrap();
            std::process::Command::new(&old)
                .args(["-n", "60", "127.0.0.1"])
                .current_dir(r"C:\Windows\System32")
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        let end = |mut p: std::process::Child| {
            p.kill().unwrap();
            p.wait().unwrap();
        };
        // The first installation, the same again, and a repair.
        for task in [Task::Install, Task::Install, Task::Repair] {
            close_later(&s, task, program(), end);
        }
        for task in [Task::Install, Task::Repair, REMOVE] {
            close_later(&s, task, mutex(&name), drop);
        }
    }

    /// A mutex as an earlier version holds it, until it is dropped.
    fn mutex(name: &str) -> OwnedHandle {
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: a NUL-terminated name; the new handle is owned by the value returned.
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            assert!(!handle.is_null());
            OwnedHandle::from_raw_handle(handle)
        }
    }

    #[test]
    fn the_waiting_can_be_given_up() {
        let t = tempfile::tempdir().unwrap();
        let s = setup(t.path(), definition("1.0.0", "instance"));
        let _open = running_lock(&s, "instance");
        let waiting = AtomicBool::new(true);
        let said = Cell::new(0);
        let done = s.run_when_closed(Task::Install, &waiting, &|_| {
            said.set(said.get() + 1);
            waiting.store(false, Relaxed);
        });
        assert_eq!((done, said.get()), (Err(Stop::AppOpen), 1));
        assert!(s.state().unwrap().is_none());
    }

    #[test]
    fn opening_is_offered_only_after_a_finished_work_and_with_the_key() {
        let t = tempfile::tempdir().unwrap();
        let mut s = setup(t.path(), definition("1.0.0", "instance"));
        let done = Ok(Outcome::default());
        assert!(s.offers_open(Task::Install, &done));
        assert!(s.offers_open(Task::Repair, &done));
        assert!(!s.offers_open(REMOVE, &done));
        for bad in [
            Ok(Outcome { partial: true, ..Outcome::default() }),
            Ok(Outcome { restart: true, ..Outcome::default() }),
            Err(Stop::AppOpen),
            Err(Stop::Failed { what: "x".into(), why: "y".into() }),
            Err(Stop::Unfinished { what: "x".into(), why: "y".into() }),
            Ok(Outcome { notes: vec![Note::StartsOld], ..Outcome::default() }),
            Ok(Outcome { notes: vec![Note::StartLost], ..Outcome::default() }),
            Ok(Outcome { notes: vec![Note::InUse("x".into())], ..Outcome::default() }),
        ] {
            assert!(!s.offers_open(Task::Install, &bad), "{bad:?}");
        }
        s.manifest.definition.open_when_done = false;
        assert!(!s.offers_open(Task::Install, &done));
    }
}
