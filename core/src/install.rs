//! Install, update and repair: the same work. The new version is written and checked beside the
//! old one, then the two change places. Until the journal says `Committed` every way out leads
//! back to the old version, also after a power cut; from then on every way leads forward.

use crate::definition::Folder;
use crate::journal::{Found, Journal, Phase, FORMAT, NAME};
use crate::package::{sha256, Manifest, Package};
use crate::secure::wide;
use crate::system::{Value, Values};
use crate::{autostart, failed, files, on, version, Job, Note, Outcome, Result, Stop};
use std::cmp::Ordering;
use std::fs::File;
use std::os::windows::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, DELETE, FILE_FLAG_DELETE_ON_CLOSE, FILE_GENERIC_WRITE,
};

/// The names in the folder of an installed setup.
pub const OWN_EXE: &str = "setup.exe";
pub const OWN_PACKAGE: &str = "package.bin";
pub const OWN_MANIFEST: &str = "installed.json";
/// The last one is there only for a moment, or after a cut.
pub(crate) const OWN: [&str; 4] = [OWN_EXE, OWN_PACKAGE, OWN_MANIFEST, "installed.json.new"];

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

/// What is installed under this id. Changes nothing. After an installation that was cut off it is
/// the version the next work goes back to first, not the new one that may already be in its place.
pub fn state(job: &Job, id: &str) -> Result<Option<State>> {
    let work = job.places.work(id);
    if let Ok(Some(_held)) = files::hold(&work, &job.places.rules, false) {
        if let Ok(Found::Journal(j)) = Journal::load(&work) {
            if j.phase == Phase::Swapping && j.new.definition.id == id {
                return Ok(j.old.map(|o| State { version: o.definition.version, whole: false }));
            }
        }
    }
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
    let any: serde_json::Value = serde_json::from_slice(&text).unwrap_or_default();
    // Written by a setup that knows more than this one.
    if any["format"].as_u64().is_some_and(|f| f > 1) {
        let version = any["definition"]["version"].as_str().filter(|v| version::valid(v));
        return Err(Stop::Newer { installed: version.unwrap_or("?").into() });
    }
    // Damaged is the same as missing: installing again puts it right.
    let good = serde_json::from_value::<Manifest>(any)
        .ok()
        .filter(|m| m.check().is_ok() && m.definition.id == id);
    Ok(good)
}

/// Our folders, held in their place, and the lock against a second setup.
pub(crate) struct Ground {
    busy: File,
    held: Vec<File>,
}

pub(crate) fn ground(job: &Job) -> Result<Ground> {
    let (p, r) = (job.places, &job.places.rules);
    let held = vec![
        files::make(&p.base(), r.open, r)?,
        files::make(&p.setup(), r.open, r)?,
        files::make(&p.state(), r.private, r)?,
    ];
    // Shared with nobody, and gone by itself with the process: there is no moment in which two
    // setups could each have a file of this name.
    let path = p.state().join("busy.lock");
    let busy = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .access_mode(FILE_GENERIC_WRITE | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(&path)
        .map_err(|e| match e.raw_os_error().map(|c| c as u32) {
            Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED) => Stop::Busy,
            _ => on(&path, "open")(e),
        })?;
    // Setups that ran when they were replaced or removed.
    for e in std::fs::read_dir(p.setup()).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = name.strip_prefix("removed-").and_then(|n| n.strip_suffix(".exe"));
        if ours.is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit())) {
            let _ = files::delete(&e.path());
        }
    }
    Ok(Ground { busy, held })
}

impl Ground {
    /// Let go, and delete our folders as far as nothing is in them.
    pub(crate) fn leave(self, job: &Job, id: &str) {
        let p = job.places;
        files::delete_empty(&p.work(id));
        drop(self.held);
        drop(self.busy);
        // Another setup that has begun meanwhile holds them.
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
    let mut held = Vec::new();
    for part in parts {
        at.push(part);
        match files::hold(&at, &job.places.rules, false)? {
            Some(f) => held.push(f),
            None => return Ok(None),
        }
    }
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

/// Is the app open? For the page that waits until it is closed. It looks for the same signs an
/// installation or a removal stops at, or the page would go on while they still refuse.
pub fn app_is_open(job: &Job, m: &Manifest) -> bool {
    // The installed version may have its lock and its programs elsewhere than the one we bring.
    let there = installed(job, &m.definition.id).ok().flatten();
    let list = there.as_ref().unwrap_or(m);
    matches!(lock_app(job, list), Err(Stop::AppOpen)) || still_runs(job, list, m)
}

/// The signs of an open app besides its lock, the same for every work and for the waiting page:
/// a program of the installed version or of an earlier one, which may not know the lock, and the
/// mutexes earlier versions held. `list` is the installed version, or `brought` without one.
pub(crate) fn still_runs(job: &Job, list: &Manifest, brought: &Manifest) -> bool {
    let earlier = |f: &Folder| {
        let path = job.places.program(&f.folder);
        let entries = std::fs::read_dir(&path).into_iter().flatten().flatten();
        let names: Vec<String> = entries.filter_map(|e| e.file_name().into_string().ok()).collect();
        files::runs(&path, names.iter().map(String::as_str))
    };
    files::runs(&job.places.app(&list.definition), paths(list))
        || list.definition.old_program.iter().chain(&brought.definition.old_program).any(earlier)
        || brought.definition.old_mutex.iter().any(|m| mutex_there(m))
}

/// Does anybody have a mutex of this name? One we may not open is there all the same.
fn mutex_there(name: &str) -> bool {
    // SAFETY: a NUL-terminated name; a handle we get is closed at once.
    unsafe {
        let handle = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide(name).as_ptr());
        if handle.is_null() {
            return std::io::Error::last_os_error().raw_os_error() == Some(ERROR_ACCESS_DENIED as i32);
        }
        CloseHandle(handle);
        true
    }
}

/// The folders down to the Start menu, held in their place. An error when one is a link.
pub(crate) fn menu(job: &Job) -> Result<Vec<File>> {
    let top = &job.places.start_menu_top;
    let mut at = Some(job.places.start_menu.as_path());
    let mut chain = Vec::new();
    while let Some(p) = at.filter(|p| p.starts_with(top)) {
        chain.push(p);
        at = p.parent();
    }
    let hold = |p: &&Path| files::hold_plain(p)?.ok_or_else(|| failed(format!("find {}", p.display()), "it is missing"));
    chain.iter().rev().map(hold).collect()
}

/// Where the shortcut is, unless its folder leads elsewhere.
pub(crate) fn link(job: &Job, d: &crate::definition::Definition) -> Result<PathBuf> {
    let link = job.places.shortcut(d);
    match link.parent().filter(|f| !files::plain_folder(f)) {
        Some(folder) => Err(Stop::Link(folder.into())),
        None => Ok(link),
    }
}

/// The lock of the app. A folder that others could have made is no place for it.
pub(crate) fn lock_or_foreign(job: &Job, m: &Manifest) -> Result<Option<File>> {
    match lock_app(job, m) {
        Err(Stop::Link(_) | Stop::Untrusted(_)) => Ok(None),
        other => other,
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
    begin(job, source, false)
}

/// The same, but only when this very version is installed.
pub fn repair(job: &Job, source: &Source) -> Result<Outcome> {
    begin(job, source, true)
}

fn begin(job: &Job, source: &Source, same: bool) -> Result<Outcome> {
    let package = Package::open(source.package)?;
    let id = package.manifest.definition.id.clone();
    let ground = ground(job)?;
    let done = installing(job, source, &package, same);
    ground.leave(job, &id);
    done
}

fn installing(job: &Job, source: &Source, package: &Package, same: bool) -> Result<Outcome> {
    let new = &package.manifest;
    let d = &new.definition;
    let Recovered { notes, start } = recover(job, &d.id)?;
    let old = installed(job, &d.id)?;
    let order = old.as_ref().map(|o| version::compare(&o.definition.version, &d.version));
    if let (Some(o), Some(Some(Ordering::Greater))) = (&old, order) {
        return Err(Stop::Newer { installed: o.definition.version.clone() });
    }
    // The installed copy may have lost its list; that is one of the things it repairs.
    if same && order != Some(Some(Ordering::Equal)) && source.setup.is_some() {
        return Err(Stop::NotInstalled);
    }
    let (app, own) = (job.places.app(d), job.places.own(&d.id));
    // The installed copy brings no setup, so it can only write its own version anew, in its place.
    if source.setup.is_none() {
        match &old {
            None if !files::there(&own.join(OWN_EXE)) => return Err(Stop::NotInstalled),
            Some(o) if o.definition.version != d.version => {
                let back = format!(
                    "the installation of {} was cut off, and version {} is back. Start the downloaded setup again",
                    d.version, o.definition.version
                );
                return Err(failed("repair", back));
            }
            // Both were written together: one of them has changed since.
            Some(o) if *o != new.stored() => return Err(Stop::Damaged("its package or its list".into())),
            _ => {}
        }
    }
    // A new name would leave the old folder and shortcut behind.
    if old.as_ref().is_some_and(|o| o.definition.name != d.name) {
        return Err(failed("update", "the app has another name now; remove the old one first"));
    }
    let _lock = lock_or_foreign(job, old.as_ref().unwrap_or(new))?;
    drop(menu(job)?);
    for f in [&app, &own] {
        files::hold(f, &job.places.rules, false)?;
    }
    if still_runs(job, old.as_ref().unwrap_or(new), new) {
        return Err(Stop::AppOpen);
    }
    enough_space(job, (new.size() + source.package.len() as u64) * 2)?;

    let link = link(job, d)?;
    let key = entry_key(&d.id);
    let mut journal = Journal {
        format: FORMAT,
        phase: Phase::Staging,
        new: new.stored(),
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
        start,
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
        if !matches!(Journal::load(&work), Ok(Found::Journal(j)) if j.phase == Phase::Committed) {
            back(job, &mut journal, &work)?;
            return Err(stop);
        }
    }
    journal.phase = Phase::Committed;
    let mut out = forward(job, &mut journal, &work);
    out.notes.splice(0..0, notes);
    Ok(out)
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
        let list = serde_json::to_vec_pretty(&j.new).map_err(|e| failed("write the list", e))?;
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
    } else if j.old.as_ref() != Some(&j.new) {
        job.step("write the list")?;
        let list = serde_json::to_vec_pretty(&j.new).map_err(|e| failed("write the list", e))?;
        let path = own.join(OWN_MANIFEST);
        files::replace(&path, &list).map_err(on(&path, "write"))?;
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
    let _menu = menu(job)?;
    let link = link(job, &j.new.definition)?;
    let folder = link.parent().unwrap_or(&link).to_path_buf();
    match bytes {
        Some(b) => {
            // With the rights of the Start menu, so everybody may read it.
            std::fs::create_dir_all(&folder).map_err(on(&folder, "create"))?;
            let _held = files::hold_plain(&folder)?;
            files::replace(&link, b).map_err(on(&link, "write"))
        }
        None => take_shortcut(&link).map_err(|w| failed(format!("delete {}", link.display()), format!("{w:?}"))),
    }
}

/// Delete the shortcut and its folder, if nothing else is in it. The Start menu has to be held.
pub(crate) fn take_shortcut(link: &Path) -> std::result::Result<(), files::Why> {
    let folder = link.parent().unwrap_or(link);
    match files::hold_plain(folder) {
        Ok(None) => return Ok(()),
        Ok(Some(_held)) => files::delete(link)?,
        Err(_) => return Err(files::Why::NotAFile),
    }
    files::delete_empty(folder);
    Ok(())
}

#[derive(Default)]
pub(crate) struct Recovered {
    pub notes: Vec<Note>,
    /// The user whose task is still to be made again. The journal is still there because of it,
    /// and the next one has to take it over.
    pub start: Option<String>,
}

/// Finish or take back what an earlier setup left behind. Only when no file of it is left may a
/// new journal be written.
pub(crate) fn recover(job: &Job, id: &str) -> Result<Recovered> {
    let work = job.places.work(id);
    let Some(held) = files::hold(&work, &job.places.rules, false)? else { return Ok(Recovered::default()) };
    let mut j = match Journal::load(&work).map_err(halfway)? {
        Found::Journal(j) if j.new.definition.id == id => *j,
        // Cut off before there was anything to write down, or after everything was done.
        Found::Nothing => {
            close(&work);
            return Ok(Recovered::default());
        }
        // Nobody can say what was going on. Whatever is in there is kept, and we start afresh.
        _ => {
            drop(held);
            let aside = job.places.state().join(format!("unreadable-{}", files::random_digits()));
            files::rename(&work, &aside, job.places.patience).map_err(on(&work, "move")).map_err(halfway)?;
            return Ok(Recovered { notes: vec![Note::Stays(aside)], start: None });
        }
    };
    let notes = if j.phase == Phase::Committed {
        forward(job, &mut j, &work).notes
    } else {
        // It may have been started again after the power cut.
        let _lock = lock_or_foreign(job, j.old.as_ref().unwrap_or(&j.new)).map_err(halfway)?;
        back(job, &mut j, &work)?
    };
    let left = ["app-new", "app-old", "own-new", "own-old"].iter().any(|k| files::there(&j.folder(&work, k)));
    if left {
        let held = notes.iter().find_map(|n| match n {
            Note::InUse(p) | Note::Stays(p) => Some(p.clone()),
            _ => None,
        });
        let held = held.unwrap_or_else(|| work.clone());
        return Err(failed("clear away the version before", format!("{} is still in use", held.display())));
    }
    Ok(Recovered { notes, start: j.start })
}

/// Between the old and the new version nothing is "as it was before".
fn halfway(s: Stop) -> Stop {
    match s {
        Stop::Failed { what, why } => Stop::Unfinished { what, why },
        Stop::Link(p) | Stop::Untrusted(p) => {
            Stop::Unfinished { what: "go back to the old version".into(), why: format!("{} is not what it should be", p.display()) }
        }
        other => other,
    }
}

/// Back to the old version. Goes by what is there, so it can be cut off and repeated.
fn back(job: &Job, j: &mut Journal, work: &Path) -> Result<Vec<Note>> {
    if j.phase == Phase::Swapping {
        undo(job, j, work).map_err(halfway)?;
        // From here on only new files are left to delete.
        j.phase = Phase::Staging;
        j.save(work).map_err(halfway)?;
    }
    let d = &j.new.definition;
    let mut notes = Vec::new();
    let (app, own) = (j.folder(work, "app-new"), j.folder(work, "own-new"));
    clear(job, &app, paths(&j.new), &job.places.app(d), &mut notes);
    // Started from Windows' list after the cut, it is this very setup that goes back.
    if files::there(&own.join(OWN_EXE)) {
        discard(job, &own.join(OWN_EXE), &mut notes);
    }
    clear(job, &own, OWN.into_iter(), &job.places.own(&d.id), &mut notes);
    if !files::there(&app) && !files::there(&own) && j.start.is_none() {
        close(work);
    }
    Ok(notes)
}

fn undo(job: &Job, j: &Journal, work: &Path) -> Result<()> {
    let d = &j.new.definition;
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
    undo(&job.places.app(d), j.had_app, "app")?;
    if j.own {
        undo(&job.places.own(&d.id), j.had_own, "own")?;
    }
    job.step("restore the shortcut")?;
    put_shortcut(job, j, j.shortcut.as_deref())?;
    job.step("restore the entry")?;
    let key = entry_key(&d.id);
    match &j.registry {
        Some(v) => job.system.set_entry(&key, v),
        None => job.system.delete_entry(&key),
    }
    .map_err(|e| failed("restore Windows' list of apps", e))
}

pub(crate) fn close(work: &Path) {
    // The journal last: as long as it is there, the rest is looked after.
    for name in ["shortcut.lnk", crate::system::TASK_FILE, "journal.json.new", NAME] {
        if files::delete(&work.join(name)).is_err() {
            return;
        }
    }
}

/// After the commit: nothing here can take the new version away again, so nothing here is an
/// error. What did not work is told, and tried again by the next setup while the journal is there.
fn forward(job: &Job, j: &mut Journal, work: &Path) -> Outcome {
    let d = j.new.definition.clone();
    let mut out = Outcome::default();
    if autostart::migrate(job, j, work, &mut out.notes) {
        for f in d.old_program.iter().rev() {
            old_program(job, f, &d.old_program, &mut out.notes);
        }
    }
    let app = job.places.app(&d);
    let aside = j.folder(work, "app-old");
    if files::there(&aside) && job.step("delete the old app").is_ok() {
        clear(job, &aside, paths(j.old.as_ref().unwrap_or(&j.new)), &app, &mut out.notes);
    }
    let own = j.folder(work, "own-old");
    if files::there(&own) && job.step("delete the old setup").is_ok() {
        discard(job, &own.join(OWN_EXE), &mut out.notes);
        clear(job, &own, OWN.into_iter(), &job.places.own(&d.id), &mut out.notes);
    }
    let _ = job.step("close the journal");
    if !files::there(&aside) && !files::there(&own) && j.start.is_none() {
        close(work);
    }
    out
}

/// Empty a folder of the work: our files are deleted, and what is not ours goes back to `home`.
/// Afterwards it is there only if one of our files is held by somebody.
fn clear<'a>(job: &Job, folder: &Path, ours: impl Iterator<Item = &'a str>, home: &Path, notes: &mut Vec<Note>) {
    if !files::there(folder) {
        return;
    }
    let mut left = files::delete_listed(folder, ours);
    // Something else that has the name of one of our files.
    left.retain(|(_, why)| *why != files::Why::NotAFile);
    give_back(job, folder, home, &|p| left.iter().any(|(l, _)| l == p), notes);
    notes.extend(left.into_iter().map(|(p, _)| Note::InUse(p)));
    files::delete_empty(folder);
}

/// What is not ours goes back to where it was, one by one, into the new version's folder.
fn give_back(job: &Job, from: &Path, to: &Path, ours: &dyn Fn(&Path) -> bool, notes: &mut Vec<Note>) {
    let spare = |p: PathBuf| {
        if !files::there(&p) {
            return p;
        }
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        p.with_file_name(format!("{name}.old-{}", files::random_digits()))
    };
    for e in std::fs::read_dir(from).into_iter().flatten().flatten() {
        let (path, target) = (e.path(), to.join(e.file_name()));
        if ours(&path) {
            continue;
        }
        let folder = e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink_dir());
        let filled = folder && std::fs::read_dir(&path).is_ok_and(|mut d| d.next().is_some());
        if filled {
            // A file of the new version may have the name of the folder.
            let target = if files::plain_folder(&target) { target } else { spare(target) };
            give_back(job, &path, &target, ours, notes);
            files::delete_empty(&path);
            continue;
        }
        let _ = job.step("give a file back");
        let target = spare(target);
        let moved = std::fs::create_dir_all(to).is_ok()
            && files::rename(&path, &target, job.places.patience).is_ok();
        notes.push(if moved { Note::Unknown(target) } else { Note::Stays(path) });
    }
}

fn old_program(job: &Job, f: &Folder, all: &[Folder], notes: &mut Vec<Note>) {
    let path = job.places.program(&f.folder);
    match crate::remove::look(job, &path, f, all) {
        Ok(Some(folder)) => {
            crate::remove::empty(&folder, &|_| true, notes, job);
            notes.extend(crate::remove::unknown(&folder));
        }
        Ok(None) => {}
        Err(_) => notes.push(Note::Foreign(path)),
    }
}

/// Delete a setup that may be running. A running one is moved out of the way and left to the
/// next restart, under a name nothing else will ever have.
pub(crate) fn discard(job: &Job, exe: &Path, notes: &mut Vec<Note>) -> Option<PathBuf> {
    if files::delete(exe).is_ok() {
        return None;
    }
    let to = job.places.setup().join(format!("removed-{}.exe", files::random()));
    let moved = files::rename(exe, &to, job.places.patience);
    // Cut off here, the next setup deletes it by its name.
    let _ = job.step("leave the setup to the restart");
    match moved {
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
