//! Remove an app: its task, what it wrote, its program and its setup, and nothing else.
//!
//! Everything is looked at before anything is deleted: a link in our place, or a folder other
//! programs could have written to, ends it with nothing changed. A file we do not know stays,
//! together with its folder, and is named in the result. While something of ours is still in
//! use, the entry in Windows' list stays, so that the removal can be tried again from there.
//! The rules come from Karasu DPI's own removal, which was audited before it moved here.

use crate::definition::{Folder, Kind};
use crate::install::{
    self, discard, entry_key, installed, paths, OWN_EXE, OWN_MANIFEST, OWN_PACKAGE,
};
use crate::package::{Manifest, Package};
use crate::{autostart, failed, files, on, Job, Note, Outcome, Result, Stop};
use std::fs::File;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// A folder of the app, held in its place.
pub(crate) struct Held {
    path: PathBuf,
    inner: Vec<PathBuf>,
    pin: File,
    files: Vec<(PathBuf, Kind)>,
}

/// Look at one folder; `None` when it is not there.
pub(crate) fn look(job: &Job, path: &Path, f: &Folder, all: &[Folder]) -> Result<Option<Held>> {
    let Some(pin) = files::hold(path, &job.places.rules, true)? else { return Ok(None) };
    let mut list = Vec::new();
    for e in std::fs::read_dir(path).map_err(on(path, "read"))? {
        let e = e.map_err(on(path, "read"))?;
        let kind = e.file_name().to_str().map_or(Kind::Unknown, |n| f.kind(n));
        if kind != Kind::Unknown {
            // Of the entry itself: links are not followed. 0x400 is a link, 0x10 a folder.
            let attributes = e.metadata().map_err(on(&e.path(), "look at"))?.file_attributes();
            if attributes & 0x410 != 0 {
                return Err(Stop::Link(e.path()));
            }
        }
        list.push((e.path(), kind));
    }
    list.sort_by(|a, b| a.0.cmp(&b.0));
    let inner = all
        .iter()
        .filter_map(|o| o.folder.strip_prefix(&f.folder)?.strip_prefix('/'))
        .map(|rest| crate::places::join(path, rest))
        .collect();
    Ok(Some(Held { path: path.into(), inner, pin, files: list }))
}

/// Delete the known files `wanted` says yes to. What stays is told.
pub(crate) fn empty(f: &Held, wanted: &dyn Fn(Kind) -> bool, notes: &mut Vec<Note>, job: &Job) {
    for (path, kind) in f.files.iter().filter(|(_, k)| *k != Kind::Unknown && wanted(*k)) {
        let deleted = job.step("delete a file").map_err(|_| files::Why::Failed);
        match deleted.and_then(|()| files::delete(path)) {
            Ok(()) => {}
            Err(files::Why::NotAFile) => notes.push(Note::Unknown(path.clone())),
            Err(files::Why::InUse) if *kind == Kind::Loaded => notes.push(at_restart(job, path)),
            Err(files::Why::InUse) => notes.push(Note::InUse(path.clone())),
            Err(files::Why::Failed) => notes.push(Note::Stays(path.clone())),
        }
    }
    if wanted(Kind::Unknown) {
        let _ = files::delete_open(&f.pin);
    }
}

/// Move a file Windows still uses to a name of its own and leave that one to the restart. Its
/// real name is never given to Windows: a new installation before the restart would lose it.
fn at_restart(job: &Job, path: &Path) -> Note {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // One that was moved before gets a new number, not a second one.
    let name = match name.rsplit_once(".old-") {
        Some((first, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => first,
        _ => &name,
    };
    let to = path.with_file_name(format!("{name}.old-{}", files::random_digits()));
    if files::rename(path, &to, job.places.patience).is_err() {
        return Note::InUse(path.into());
    }
    if job.system.delete_at_restart(&to).is_err() {
        return Note::Stays(to);
    }
    Note::AtRestart(to)
}

/// Remove the app with this id. `package` is what the running setup brings, for the case that
/// the list of the installed version is gone.
pub fn remove(job: &Job, id: &str, package: Option<&Package>, keep_settings: bool) -> Result<Outcome> {
    let ground = install::ground(job)?;
    let done = removing(job, id, package, keep_settings);
    ground.leave(job, id);
    if let Ok(out) = &done {
        // Our folders are empty as soon as the setup's own file is gone.
        if out.notes.iter().any(|n| matches!(n, Note::AtRestart(p) if p.starts_with(job.places.setup()))) {
            for f in [job.places.setup(), job.places.base()] {
                let _ = job.system.delete_at_restart(&f);
            }
        }
    }
    done
}

fn removing(job: &Job, id: &str, package: Option<&Package>, keep: bool) -> Result<Outcome> {
    let before = install::recover(job, id)?;
    let mut out = Outcome { notes: before.notes, ..Outcome::default() };
    let earlier = out.notes.len();
    let list = match installed(job, id)? {
        Some(m) => m,
        None => {
            // Something of an app without its list: the entry in Windows or its folder.
            let m = package.map(|p| p.manifest.clone()).filter(|m| m.definition.id == id);
            let m = m.ok_or(Stop::NotInstalled)?;
            let entry = job.system.entry(&entry_key(id)).map_err(|e| failed("read Windows' list of apps", e))?;
            if entry.is_none() && !files::there(&job.places.app(&m.definition)) {
                files::delete_empty(&job.places.own(id));
                return Err(Stop::NotInstalled);
            }
            m
        }
    };
    let d = &list.definition;

    // First a look at everything.
    let lock = install::lock_or_foreign(job, &list)?;
    let mut data = Vec::new();
    for f in &d.data {
        // Only below a folder we hold: a link could take the place of one that is missing.
        if !below_held(f, &data) {
            continue;
        }
        let path = job.places.data(&f.folder);
        match look(job, &path, f, &d.data) {
            Ok(Some(held)) => data.push((f, held)),
            Ok(None) => {}
            // Anybody can make a folder in ProgramData before the app does. That must not keep
            // the app here for ever, and what is in it is not ours to judge.
            Err(Stop::Link(p) | Stop::Untrusted(p)) if p == path => {
                out.notes.push(Note::Foreign(p));
            }
            Err(e) => return Err(e),
        }
    }
    let mut programs = Vec::new();
    for f in &d.old_program {
        if below_held(f, &programs) {
            if let Some(held) = look(job, &job.places.program(&f.folder), f, &d.old_program)? {
                programs.push((f, held));
            }
        }
    }
    let programs: Vec<Held> = programs.into_iter().rev().map(|(_, held)| held).collect();
    // What the app moved out of its way beside a data folder is told, and never touched. Inside
    // one of our data folders it is named anyway, as something that is not ours.
    for f in d.data.iter().filter(|f| !f.folder.contains('/')) {
        let prefix = format!("{}.untrusted-", f.folder.to_ascii_lowercase());
        let beside = std::fs::read_dir(&job.places.program_data).into_iter().flatten().flatten();
        let mut found: Vec<PathBuf> = beside
            .filter(|e| e.file_name().to_string_lossy().to_ascii_lowercase().starts_with(&prefix))
            .map(|e| e.path())
            .collect();
        found.sort();
        out.notes.extend(found.into_iter().map(Note::Foreign));
    }
    let app = job.places.app(d);
    files::hold(&app, &job.places.rules, false)?;
    files::hold(&job.places.own(id), &job.places.rules, false)?;
    let _menu = install::menu(job)?;
    let link = install::link(job, d)?;
    let brought = package.map(|p| &p.manifest).filter(|m| m.definition.id == id);
    if install::still_runs(job, &list, brought.unwrap_or(&list)) {
        return Err(Stop::AppOpen);
    }

    // The task first, so that a removal cut short does not start the app at the next logon.
    job.step("delete the task")?;
    // One that is still to be made again is not wanted any more.
    install::close(&job.places.work(id));
    autostart::remove(job, d, &mut out.notes).map_err(|e| failed("switch off \"Start with Windows\"", e))?;

    // Only out of a folder we hold: one that was left alone may lead anywhere.
    let lock_file = d
        .lock
        .as_ref()
        .filter(|l| l.rsplit_once('/').is_some_and(|(dir, _)| data.iter().any(|(f, _)| f.folder == dir)))
        .map(|l| job.places.data(l));
    let mut rest = Vec::new();
    // From the innermost folder outwards; the lock and the settings wait.
    for (f, held) in data.into_iter().rev() {
        let mut held = held;
        let has = held.files.iter().any(|(_, k)| *k == Kind::Settings);
        held.files.retain(|(p, _)| Some(p) != lock_file.as_ref());
        empty(&held, &|k| k != Kind::Settings && k != Kind::Unknown, &mut out.notes, job);
        out.kept |= has && keep;
        rest.push((f, held));
    }
    for p in programs {
        empty(&p, &|_| true, &mut out.notes, job);
        out.notes.extend(unknown(&p));
    }
    if !keep {
        for (_, held) in &rest {
            empty(held, &|k| k == Kind::Settings, &mut out.notes, job);
        }
    }
    if job.step("delete the shortcut").is_err() || install::take_shortcut(&link).is_err() {
        out.notes.push(Note::Stays(link.clone()));
    }
    let left = match job.step("delete the app") {
        Ok(()) => files::delete_listed(&app, paths(&list)),
        Err(_) => vec![(app.clone(), files::Why::Failed)],
    };
    for (p, why) in left {
        out.notes.push(if why == files::Why::NotAFile { Note::Unknown(p) } else { Note::InUse(p) });
    }
    // What an earlier setup left behind does not count.
    out.partial = out.notes[earlier..].iter().any(|n| matches!(n, Note::InUse(_) | Note::Stays(_)));
    out.restart = out.notes[earlier..].iter().any(|n| matches!(n, Note::AtRestart(_)));

    // Now nothing can start the app from its place, and the lock may go.
    if !out.partial {
        if let Some(l) = &lock_file {
            if files::delete(l).is_err() {
                out.notes.push(Note::InUse(l.clone()));
                out.partial = true;
            }
        }
    }
    drop(lock);
    // By value: a folder counts as filled while one in it is still held.
    for (_, held) in rest {
        out.notes.extend(unknown(&held));
        // Fails for a folder that still holds something, as it should.
        if files::delete_open(&held.pin).is_err() && out.restart {
            let _ = job.system.delete_at_restart(&held.path);
        }
    }
    for e in std::fs::read_dir(&app).into_iter().flatten().flatten() {
        let ours = out.notes.iter().any(|n| {
            matches!(n, Note::InUse(p) | Note::Stays(p) | Note::Unknown(p) if p.starts_with(e.path()))
        });
        if !ours {
            out.notes.push(Note::Unknown(e.path()));
        }
    }
    if out.partial || job.step("delete the entry").is_err() {
        out.partial = true;
        return Ok(out);
    }
    if let Err(e) = job.system.delete_entry(&entry_key(id)) {
        return Err(Stop::Unfinished { what: "delete the entry in Windows' list".into(), why: e.to_string() });
    }
    // Last our own setup: until here the removal could be started again from Windows' list. Its
    // list goes last of all: while it is there, a downloaded setup can finish this.
    let own = job.places.own(id);
    let _ = job.step("delete the setup");
    discard(job, &own.join(OWN_EXE), &mut out.notes);
    for name in [OWN_PACKAGE, "installed.json.new", OWN_MANIFEST] {
        let _ = job.step("delete a file of the setup");
        if files::delete(&own.join(name)).is_err() {
            out.notes.push(Note::Stays(own.join(name)));
        }
    }
    if !files::delete_empty(&own) {
        for e in std::fs::read_dir(&own).into_iter().flatten().flatten() {
            if !install::OWN.iter().any(|n| e.file_name() == *n) {
                out.notes.push(Note::Unknown(e.path()));
            }
        }
    }
    Ok(out)
}

/// Is the folder around this one held? The outermost ones lie in Windows' own folders.
fn below_held(f: &Folder, held: &[(&Folder, Held)]) -> bool {
    f.folder.rsplit_once('/').is_none_or(|(parent, _)| held.iter().any(|(o, _)| o.folder == parent))
}

/// What is not ours and still there. A folder of ours in it speaks for itself.
pub(crate) fn unknown(f: &Held) -> Vec<Note> {
    f.files
        .iter()
        .filter(|(p, k)| *k == Kind::Unknown && !f.inner.contains(p) && files::there(p))
        .map(|(p, _)| Note::Unknown(p.clone()))
        .collect()
}

/// Are there settings that a removal could keep?
pub fn has_settings(job: &Job, m: &Manifest) -> bool {
    m.definition.data.iter().any(|f| {
        std::fs::read_dir(job.places.data(&f.folder)).into_iter().flatten().flatten().any(|e| {
            e.file_name().to_str().is_some_and(|n| f.kind(n) == Kind::Settings)
        })
    })
}
