//! Install, update and repair: the same work. The new version is written and checked beside the
//! old one, then the two change places. Until the journal says `Committed` every way out leads
//! back to the old version, also after a power cut; from then on every way leads forward.

use crate::definition::Folder;
use crate::journal::{Journal, Phase};
use crate::package::{sha256, Manifest, Package};
use crate::secure::wide;
use crate::system::{Value, Values};
use crate::{autostart, failed, files, on, version, Job, Note, Outcome, Result, Stop};
use std::cmp::Ordering;
use std::fs::File;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

/// The names in the folder of an installed setup.
pub const OWN_EXE: &str = "setup.exe";
pub const OWN_PACKAGE: &str = "package.bin";
pub const OWN_MANIFEST: &str = "installed.json";
const OWN: [&str; 3] = [OWN_EXE, OWN_PACKAGE, OWN_MANIFEST];

/// What the running setup brings.
pub struct Source<'a> {
    /// All bytes of the package, from the memory of the running program.
    pub package: &'a [u8],
    /// The setup without its package, for the copy that stays. `None` when that copy is running.
    pub setup: Option<&'a [u8]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub version: String,
    /// The program is there too, not only its setup.
    pub whole: bool,
}

pub fn entry_key(id: &str) -> String {
    format!("Karasu.{id}")
}

/// What is installed under this id. Changes nothing.
pub fn state(job: &Job, id: &str) -> Result<Option<State>> {
    Ok(installed(job, id)?.map(|m| {
        let app = job.places.app(&m.definition);
        let whole = m.files.iter().all(|f| {
            std::fs::symlink_metadata(crate::places::join(&app, &f.path)).is_ok_and(|x| x.len() == f.size)
        });
        State { version: m.definition.version, whole }
    }))
}

/// The list of the installed version, from our protected folder.
pub(crate) fn installed(job: &Job, id: &str) -> Result<Option<Manifest>> {
    let own = job.places.own(id);
    for folder in [job.places.base(), job.places.setup(), own.clone()] {
        if files::hold(&folder, &job.places.rules, false)?.is_none() {
            return Ok(None);
        }
    }
    let path = own.join(OWN_MANIFEST);
    let text = match std::fs::read(&path) {
        Ok(t) => t,
        Err(e) if files::missing(&e) => return Ok(None),
        Err(e) => return Err(on(&path, "read")(e)),
    };
    // Damaged is the same as missing: installing again puts it right.
    let good = serde_json::from_slice::<Manifest>(&text)
        .ok()
        .filter(|m| m.check().is_ok() && m.definition.id == id);
    Ok(good)
}

/// Our folders, held in their place, and the lock against a second setup.
pub(crate) struct Ground {
    busy: File,
    _held: Vec<File>,
}

pub(crate) fn ground(job: &Job) -> Result<Ground> {
    let (p, r) = (job.places, &job.places.rules);
    let held = vec![
        files::make(&p.base(), r.open, r)?,
        files::make(&p.setup(), r.open, r)?,
        files::make(&p.state(), r.private, r)?,
    ];
    let path = p.state().join("busy.lock");
    let busy = File::options().write(true).create(true).truncate(false).open(&path).map_err(on(&path, "open"))?;
    match busy.try_lock() {
        // It was deleted by the setup we waited for: the next one would lock another file.
        Ok(()) if !files::there(&path) => Err(Stop::Busy),
        Ok(()) => Ok(Ground { busy, _held: held }),
        Err(std::fs::TryLockError::WouldBlock) => Err(Stop::Busy),
        Err(std::fs::TryLockError::Error(e)) => Err(on(&path, "lock")(e)),
    }
}

impl Ground {
    /// Let go, and delete our folders as far as nothing is in them.
    pub(crate) fn leave(self, job: &Job, id: &str) {
        let p = job.places;
        files::delete_empty(&p.work(id));
        drop(self._held);
        // While it is locked no other setup is between its first steps.
        let others = std::fs::read_dir(p.state()).map_or(true, |d| {
            d.flatten().any(|e| e.file_name() != "busy.lock")
        });
        if !others {
            let _ = files::delete(&p.state().join("busy.lock"));
        }
        drop(self.busy);
        for f in [p.state(), p.setup(), p.base()] {
            files::delete_empty(&f);
        }
    }
}

/// Take the lock the app holds while it runs, so that it cannot start meanwhile.
/// `None` when the app was never started here.
pub(crate) fn lock_app(job: &Job, m: &Manifest) -> Result<Option<File>> {
    let Some(lock) = &m.definition.lock else { return Ok(None) };
    let mut at = job.places.program_data.clone();
    let mut parts: Vec<&str> = lock.split('/').collect();
    let name = parts.pop().unwrap_or_default();
    for part in parts {
        at.push(part);
        if files::hold(&at, &job.places.rules, false)?.is_none() {
            return Ok(None);
        }
    }
    use std::os::windows::fs::OpenOptionsExt;
    let path = at.join(name);
    if files::there(&path) && std::fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return Err(Stop::Link(path));
    }
    // Not asking for the right to delete: old versions do not share it.
    let f = match File::options().read(true).write(true).share_mode(7).open(&path) {
        Ok(f) => f,
        Err(e) if files::missing(&e) => return Ok(None),
        Err(e) if e.raw_os_error() == Some(32) => return Err(Stop::AppOpen),
        Err(e) => return Err(on(&path, "open")(e)),
    };
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Err(Stop::AppOpen),
        Err(std::fs::TryLockError::Error(e)) => Err(on(&path, "lock")(e)),
    }
}

/// Is the app open? For the page that waits until it is closed.
pub fn app_is_open(job: &Job, m: &Manifest) -> bool {
    matches!(lock_app(job, m), Err(Stop::AppOpen))
        || files::runs(&job.places.app(&m.definition), paths(m))
}

/// Where the shortcut is, unless its folder leads elsewhere.
pub(crate) fn link(job: &Job, d: &crate::definition::Definition) -> Result<PathBuf> {
    let link = job.places.shortcut(d);
    match link.parent().filter(|f| !files::plain_folder(f)) {
        Some(folder) => Err(Stop::Link(folder.into())),
        None => Ok(link),
    }
}

pub(crate) fn paths(m: &Manifest) -> impl Iterator<Item = &str> {
    m.files.iter().map(|f| f.path.as_str())
}

fn entry(job: &Job, m: &Manifest, own_size: u64) -> Values {
    let d = &m.definition;
    let setup = job.places.own(&d.id).join(OWN_EXE).display().to_string();
    let app = job.places.app(d);
    let text = |s: String| Value::Text(s);
    let mut v = Values::from([
        ("DisplayName".into(), text(d.name.clone())),
        ("DisplayVersion".into(), text(d.version.clone())),
        ("Publisher".into(), text(d.publisher.clone())),
        ("DisplayIcon".into(), text(app.join(&d.exe).display().to_string())),
        ("InstallLocation".into(), text(app.display().to_string())),
        ("UninstallString".into(), text(format!("\"{setup}\" --uninstall"))),
        ("QuietUninstallString".into(), text(format!("\"{setup}\" --uninstall --silent"))),
        ("ModifyPath".into(), text(format!("\"{setup}\""))),
        ("NoRepair".into(), Value::Number(1)),
        ("EstimatedSize".into(), Value::Number(((m.size() + own_size) / 1024) as u32)),
    ]);
    if let Some(w) = &d.website {
        v.insert("URLInfoAbout".into(), text(w.clone()));
    }
    v
}

fn enough_space(job: &Job, need: u64) -> Result<()> {
    let mut free = 0u64;
    // SAFETY: a NUL-terminated path of an existing folder and a valid out pointer.
    let ok = unsafe {
        GetDiskFreeSpaceExW(wide(job.places.base()).as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut())
    };
    if ok != 0 && free < need {
        return Err(failed("write the files", format!("{} MB of free space are needed", need / 1_000_000 + 1)));
    }
    Ok(())
}

/// Install this version, replace an earlier one, or write the same one anew.
pub fn install(job: &Job, source: &Source) -> Result<Outcome> {
    let package = Package::open(source.package)?;
    let id = package.manifest.definition.id.clone();
    let ground = ground(job)?;
    let done = installing(job, source, &package);
    ground.leave(job, &id);
    done
}

fn installing(job: &Job, source: &Source, package: &Package) -> Result<Outcome> {
    let new = &package.manifest;
    let d = &new.definition;
    recover(job, &d.id)?;
    let old = installed(job, &d.id)?;
    if let Some(o) = &old {
        if version::compare(&o.definition.version, &d.version) == Some(Ordering::Greater) {
            return Err(Stop::Newer { installed: o.definition.version.clone() });
        }
    }
    let (app, own) = (job.places.app(d), job.places.own(&d.id));
    // A new name would leave the old folder and shortcut behind.
    if old.as_ref().is_some_and(|o| o.definition.name != d.name) {
        return Err(failed("update", "the app has another name now; remove the old one first"));
    }
    let _lock = match lock_app(job, old.as_ref().unwrap_or(new)) {
        // The app itself deals with a folder it cannot trust when it starts.
        Err(Stop::Link(_) | Stop::Untrusted(_)) => None,
        other => other?,
    };
    for f in [&app, &own] {
        files::hold(f, &job.places.rules, false)?;
    }
    if files::runs(&app, paths(old.as_ref().unwrap_or(new))) {
        return Err(Stop::AppOpen);
    }
    enough_space(job, (new.size() + source.package.len() as u64) * 2)?;

    let link = link(job, d)?;
    let key = entry_key(&d.id);
    let mut journal = Journal {
        phase: Phase::Staging,
        new: new.clone(),
        old,
        had_app: files::there(&app),
        had_own: files::there(&own),
        own: source.setup.is_some(),
        mark: files::random(),
        registry: job.system.entry(&key).map_err(|e| failed("read Windows' list of apps", e))?,
        shortcut: match std::fs::read(&link) {
            Ok(b) => Some(b),
            Err(e) if files::missing(&e) => None,
            Err(e) => return Err(on(&link, "read")(e)),
        },
    };
    let work = job.places.work(&d.id);
    let _work = files::make(&work, job.places.rules.private, &job.places.rules)?;
    journal.save(&work)?;
    let swapped = stage(job, source, package, &journal, &work)
        .and_then(|()| {
            journal.phase = Phase::Swapping;
            journal.save(&work)
        })
        .and_then(|()| swap(job, source, &journal, &work))
        .and_then(|()| {
            job.step("commit")?;
            let done = Journal { phase: Phase::Committed, ..journal.clone() };
            done.save(&work)
        });
    if let Err(stop) = swapped {
        // Saving can fail after the new text is in place; then the work counts as done.
        if !matches!(Journal::load(&work), Ok(Some(j)) if j.phase == Phase::Committed) {
            back(job, &journal, &work)?;
            return Err(stop);
        }
    }
    journal.phase = Phase::Committed;
    Ok(forward(job, &journal, &work))
}

/// Everything new, complete and checked, in the work folder.
fn stage(job: &Job, source: &Source, package: &Package, j: &Journal, work: &Path) -> Result<()> {
    let rules = &job.places.rules;
    let app = j.folder(work, "app-new");
    job.step("stage the app")?;
    // With the rights it will have in its place.
    let _held = files::make(&app, rules.open, rules)?;
    for (i, f) in package.manifest.files.iter().enumerate() {
        job.step("stage a file")?;
        let bytes = package.file(i)?;
        let path = crate::places::join(&app, &f.path);
        if let Some((folders, _)) = f.path.rsplit_once('/') {
            let folders = crate::places::join(&app, folders);
            std::fs::create_dir_all(&folders).map_err(on(&folders, "create"))?;
        }
        put(&path, &bytes, &f.sha256)?;
    }
    if let Some(setup) = source.setup {
        let own = j.folder(work, "own-new");
        job.step("stage the setup")?;
        let _held = files::make(&own, rules.open, rules)?;
        let list = serde_json::to_vec_pretty(&package.manifest).map_err(|e| failed("write the list", e))?;
        for (name, bytes) in [(OWN_EXE, setup), (OWN_PACKAGE, source.package), (OWN_MANIFEST, &list)] {
            put(&own.join(name), bytes, &sha256(bytes))?;
        }
    }
    Ok(())
}

/// Write a file and read it back.
fn put(path: &Path, bytes: &[u8], hash: &str) -> Result<()> {
    files::write_new(path, bytes).map_err(on(path, "write"))?;
    let read = std::fs::read(path).map_err(on(path, "read"))?;
    if sha256(&read) != hash {
        return Err(failed(format!("write {}", path.display()), "it reads differently from what was written"));
    }
    Ok(())
}

fn swap(job: &Job, source: &Source, j: &Journal, work: &Path) -> Result<()> {
    let d = &j.new.definition;
    let (app, own) = (job.places.app(d), job.places.own(&d.id));
    let rename = |from: &Path, to: &Path| {
        files::rename(from, to, job.places.patience).map_err(on(from, "move"))
    };
    if j.had_app {
        job.step("move the old app aside")?;
        let aside = j.folder(work, "app-old");
        rename(&app, &aside)?;
        // Nobody can start it any more, so this answer holds.
        if files::runs(&aside, paths(j.old.as_ref().unwrap_or(&j.new))) {
            return Err(Stop::AppOpen);
        }
    }
    job.step("move the new app in")?;
    rename(&j.folder(work, "app-new"), &app)?;
    if j.own {
        if j.had_own {
            job.step("move the old setup aside")?;
            rename(&own, &j.folder(work, "own-old"))?;
        }
        job.step("move the new setup in")?;
        rename(&j.folder(work, "own-new"), &own)?;
    }
    job.step("write the shortcut")?;
    let draft = work.join("shortcut.lnk");
    let _ = files::delete(&draft);
    let about = format!("Opens {}", d.name);
    crate::system::shortcut(&draft, &app.join(&d.exe), &about).map_err(|e| failed("make the shortcut", e))?;
    let bytes = std::fs::read(&draft).map_err(on(&draft, "read"))?;
    let _ = files::delete(&draft);
    put_shortcut(job, j, Some(&bytes))?;
    job.step("write Windows' list")?;
    let own_size = source.setup.map_or(0, <[u8]>::len) + source.package.len();
    let set = job.system.set_entry(&entry_key(&d.id), &entry(job, &j.new, own_size as u64));
    set.map_err(|e| failed("write Windows' list of apps", e))
}

fn put_shortcut(job: &Job, j: &Journal, bytes: Option<&[u8]>) -> Result<()> {
    let link = link(job, &j.new.definition)?;
    let folder = link.parent().unwrap_or(&link).to_path_buf();
    match bytes {
        Some(b) => {
            // From the Start menu's own folder, so everybody may read it.
            std::fs::create_dir_all(&folder).map_err(on(&folder, "create"))?;
            files::replace(&link, b).map_err(on(&link, "write"))
        }
        None => {
            files::delete(&link).map_err(|w| failed(format!("delete {}", link.display()), format!("{w:?}")))?;
            files::delete_empty(&folder);
            Ok(())
        }
    }
}

/// Finish or take back what an earlier setup left behind.
pub(crate) fn recover(job: &Job, id: &str) -> Result<()> {
    let work = job.places.work(id);
    let Some(_held) = files::hold(&work, &job.places.rules, false)? else { return Ok(()) };
    let Some(j) = Journal::load(&work)? else {
        // Cut off before there was anything to write down, or after everything was done.
        let _ = files::delete(&work.join("journal.json.new"));
        return Ok(());
    };
    if j.new.definition.id != id {
        return Err(Stop::Unfinished { what: "read the journal".into(), why: "another app".into() });
    }
    if j.phase == Phase::Committed {
        forward(job, &j, &work);
        Ok(())
    } else {
        // It may have been started again after the power cut.
        let _lock = match lock_app(job, j.old.as_ref().unwrap_or(&j.new)) {
            Err(Stop::Link(_) | Stop::Untrusted(_)) => None,
            other => other?,
        };
        back(job, &j, &work)
    }
}

/// Back to the old version. Goes by what is there, so it can be cut off and repeated.
fn back(job: &Job, j: &Journal, work: &Path) -> Result<()> {
    let d = &j.new.definition;
    let unfinished = |what: &str| {
        let what = what.to_string();
        move |s: Stop| match s {
            Stop::Failed { what: w, why } => Stop::Unfinished { what: format!("{what}: {w}"), why },
            other => Stop::Unfinished { what, why: format!("{other:?}") },
        }
    };
    let undo = |place: &Path, had: bool, kind: &str| -> Result<()> {
        let rename = |from: &Path, to: &Path| {
            files::rename(from, to, job.places.patience).map_err(on(from, "move"))
        };
        let (new, old) = (j.folder(work, &format!("{kind}-new")), j.folder(work, &format!("{kind}-old")));
        // The new one is in its place exactly when it has left the work folder.
        let moved_in = files::there(place) && !files::there(&new) && (!had || files::there(&old));
        if moved_in {
            job.step("take the new version out")?;
            rename(place, &new)?;
        }
        if files::there(&old) {
            job.step("move the old version back")?;
            rename(&old, place)?;
        }
        Ok(())
    };
    if j.phase == Phase::Swapping {
        undo(&job.places.app(d), j.had_app, "app").map_err(unfinished("go back"))?;
        if j.own {
            undo(&job.places.own(&d.id), j.had_own, "own").map_err(unfinished("go back"))?;
        }
        job.step("restore the shortcut").map_err(unfinished("go back"))?;
        put_shortcut(job, j, j.shortcut.as_deref()).map_err(unfinished("go back"))?;
        let key = entry_key(&d.id);
        match &j.registry {
            Some(v) => job.system.set_entry(&key, v),
            None => job.system.delete_entry(&key),
        }
        .map_err(|e| unfinished("go back")(failed("restore Windows' list of apps", e)))?;
    }
    files::delete_listed(&j.folder(work, "app-new"), paths(&j.new));
    files::delete_listed(&j.folder(work, "own-new"), OWN.into_iter());
    close(work);
    Ok(())
}

fn close(work: &Path) {
    for name in ["shortcut.lnk", "journal.json.new", crate::journal::NAME] {
        let _ = files::delete(&work.join(name));
    }
}

/// After the commit: nothing here can take the new version away again, so nothing here is an
/// error. What did not work is told, and tried again by the next setup.
fn forward(job: &Job, j: &Journal, work: &Path) -> Outcome {
    let d = &j.new.definition;
    let mut out = Outcome::default();
    if job.step("clean up").is_err() {
        return out;
    }
    if autostart::migrate(job, d, &mut out.notes) {
        for f in d.old_program.iter().rev() {
            old_program(job, f, &d.old_program, &mut out.notes);
        }
    }
    let app = job.places.app(d);
    let aside = j.folder(work, "app-old");
    if files::there(&aside) {
        let known = j.old.as_ref().unwrap_or(&j.new);
        let left = files::delete_listed(&aside, paths(known));
        // What is not ours goes back to where it was.
        for e in std::fs::read_dir(&aside).into_iter().flatten().flatten() {
            if left.iter().any(|(p, _)| p.starts_with(e.path())) {
                continue;
            }
            let mut to = app.join(e.file_name());
            if files::there(&to) {
                to = app.join(format!("{}.old-{}", e.file_name().to_string_lossy(), files::random_digits()));
            }
            let moved = files::rename(&e.path(), &to, job.places.patience);
            out.notes.push(Note::Unknown(if moved.is_ok() { to } else { e.path() }));
        }
        out.notes.extend(left.into_iter().map(|(p, _)| Note::InUse(p)));
        files::delete_empty(&aside);
    }
    let own = j.folder(work, "own-old");
    if files::there(&own) {
        discard(job, &own.join(OWN_EXE), &mut out.notes);
        for (p, _) in files::delete_listed(&own, OWN.into_iter()) {
            out.notes.push(Note::InUse(p));
        }
    }
    if !files::there(&aside) && !files::there(&own) {
        close(work);
    }
    out
}

fn old_program(job: &Job, f: &Folder, all: &[Folder], notes: &mut Vec<Note>) {
    let path = job.places.program(&f.folder);
    match crate::remove::look(job, &path, f, all) {
        Ok(Some(folder)) => {
            crate::remove::empty(&folder, &|_| true, notes, job);
            notes.extend(crate::remove::unknown(&folder));
        }
        Ok(None) => {}
        Err(_) => notes.push(Note::Stays(path)),
    }
}

/// Delete a setup that may be running. A running one is moved out of the way and left to the
/// next restart, under a name nothing else will ever have.
pub(crate) fn discard(job: &Job, exe: &Path, notes: &mut Vec<Note>) -> Option<PathBuf> {
    if files::delete(exe).is_ok() {
        return None;
    }
    let to = job.places.setup().join(format!("removed-{}.exe", files::random()));
    match files::rename(exe, &to, job.places.patience) {
        Ok(()) if job.system.delete_at_restart(&to).is_ok() => {
            notes.push(Note::AtRestart(to.clone()));
            Some(to)
        }
        Ok(()) => {
            notes.push(Note::Stays(to));
            None
        }
        Err(_) => {
            notes.push(Note::InUse(exe.into()));
            None
        }
    }
}
