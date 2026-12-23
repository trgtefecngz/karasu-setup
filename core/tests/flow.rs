//! Whole installations and removals in temporary folders, with every step failing once and being
//! cut off once.

use karasu_setup_core::autostart::task_xml;
use karasu_setup_core::definition::{Autostart, Definition, Folder};
use karasu_setup_core::install::{install, state, Source, State};
use karasu_setup_core::package::{build, Package};
use karasu_setup_core::places::Places;
use karasu_setup_core::remove::remove;
use karasu_setup_core::system::{Pretend, System};
use karasu_setup_core::{Job, Note, Outcome, Stop};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const ID: &str = "karasu-test";
const SID: &str = "S-1-5-21-1-2-3-1001";

fn definition(version: &str) -> Definition {
    let s = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let folder = |f: &str, files: &[&str], settings: &[&str], loaded: &[&str]| Folder {
        folder: f.into(),
        files: s(files),
        settings: s(settings),
        loaded: s(loaded),
    };
    Definition {
        id: ID.into(),
        name: "Karasu Test".into(),
        publisher: "Karasu".into(),
        version: version.into(),
        exe: "karasu-test.exe".into(),
        website: Some("https://example.com/".into()),
        lock: Some("KarasuTest/instance/app.lock".into()),
        data: vec![
            folder("KarasuTest", &["cache.toml"], &["config.toml"], &[]),
            folder("KarasuTest/bin", &[], &[], &["driver.sys", "driver.sys.old-{n}"]),
            folder("KarasuTest/logs", &["app.log.####-##-##"], &[], &[]),
            folder("KarasuTest/instance", &["app.lock"], &[], &[]),
        ],
        old_program: vec![folder("KarasuTest", &["karasu-test.exe"], &[], &[])],
        autostart: Some(Autostart {
            task: "Karasu Test".into(),
            arguments: "--autostart".into(),
            old_exe: Some("KarasuTest/karasu-test.exe".into()),
        }),
    }
}

/// `1.0.0` has a file more than the later ones.
fn package(version: &str) -> Vec<u8> {
    let mut files = vec![
        ("karasu-test.exe".to_string(), format!("app {version}").into_bytes()),
        ("docs/read me.txt".to_string(), format!("text {version}").into_bytes()),
    ];
    if version == "1.0.0" {
        files.push(("old/gone.txt".into(), b"old".to_vec()));
    }
    build(definition(version), &files).unwrap()
}

type Tree = BTreeMap<PathBuf, Option<Vec<u8>>>;

struct Rig {
    dir: tempfile::TempDir,
    places: Places,
    system: Pretend,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let places = Places::below(&dir.path().join("pc")).unwrap();
    let system = Pretend::new(&dir.path().join("windows")).unwrap();
    Rig { dir, places, system }
}

fn go(_: &str) -> std::io::Result<()> {
    Ok(())
}

impl Rig {
    fn job<'a>(&'a self, before: &'a dyn Fn(&str) -> std::io::Result<()>) -> Job<'a> {
        Job { places: &self.places, system: &self.system, before }
    }
    fn install(&self, version: &str) -> Result<Outcome, Stop> {
        self.install_with(version, &go)
    }
    fn install_with(&self, version: &str, before: &dyn Fn(&str) -> std::io::Result<()>) -> Result<Outcome, Stop> {
        let setup = format!("setup {version}");
        install(&self.job(before), &Source { package: &package(version), setup: Some(setup.as_bytes()) })
    }
    fn remove(&self, keep: bool) -> Result<Outcome, Stop> {
        remove(&self.job(&go), ID, None, keep)
    }
    fn state(&self) -> Option<State> {
        state(&self.job(&go), ID).unwrap()
    }
    fn app(&self, file: &str) -> PathBuf {
        self.places.program_files.join("Karasu").join("Karasu Test").join(file)
    }
    fn setup(&self, file: &str) -> PathBuf {
        self.places.program_files.join("Karasu").join("Setup").join(file)
    }
    fn data(&self, file: &str) -> PathBuf {
        self.places.program_data.join("KarasuTest").join(file)
    }
    fn link(&self) -> PathBuf {
        self.places.start_menu.join("Karasu").join("Karasu Test.lnk")
    }
    fn tree(&self) -> Tree {
        tree(&self.dir.path().join("pc"))
    }
    /// Files, folders, the entry and the task.
    fn all(&self) -> (Tree, String) {
        let entry = self.system.entry("Karasu.karasu-test").unwrap();
        (self.tree(), format!("{entry:?} {:?}", self.system.task("Karasu Test").unwrap()))
    }
    fn write(&self, path: PathBuf, text: &str) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
    /// What the app leaves in its folders.
    fn used(&self) {
        for f in ["config.toml", "cache.toml", "logs/app.log.2026-12-23", "instance/app.lock", "bin/driver.sys"] {
            self.write(self.data(f), f);
        }
    }
    fn is_whole(&self, version: &str) {
        assert_eq!(self.state(), Some(State { version: version.into(), whole: true }));
        assert_eq!(fs::read_to_string(self.app("karasu-test.exe")).unwrap(), format!("app {version}"));
        assert_eq!(fs::read_to_string(self.app("docs/read me.txt")).unwrap(), format!("text {version}"));
        assert_eq!(fs::read_to_string(self.setup("karasu-test/setup.exe")).unwrap(), format!("setup {version}"));
        assert_eq!(fs::read(self.setup("karasu-test/package.bin")).unwrap(), package(version));
        assert_eq!(self.app("old").exists(), version == "1.0.0");
        assert!(self.link().exists());
        let entry = format!("{:?}", self.system.entry("Karasu.karasu-test").unwrap().unwrap());
        assert!(entry.contains(&format!("\"DisplayVersion\": Text(\"{version}\")")), "{entry}");
        // Nothing of the work is left.
        assert!(!self.setup("state").exists(), "{:#?}", self.tree().keys());
    }
    fn nothing_left(&self) {
        let tree = self.tree();
        assert_eq!(tree.len(), 3, "{:#?}", tree.keys());
        assert_eq!(self.system.entry("Karasu.karasu-test").unwrap(), None);
        assert_eq!(self.system.task("Karasu Test").unwrap(), None);
    }
}

fn tree(root: &Path) -> Tree {
    fn walk(dir: &Path, out: &mut Tree) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let t = e.file_type().unwrap();
            out.insert(e.path(), t.is_file().then(|| fs::read(e.path()).unwrap()));
            if t.is_dir() {
                walk(&e.path(), out);
            }
        }
    }
    let mut out = Tree::new();
    walk(root, &mut out);
    out
}

fn junction(link: &Path, target: &Path) {
    let done = Command::new("cmd").args(["/C", "mklink", "/J"]).args([link, target]).output().unwrap();
    assert!(done.status.success());
}

/// Runs a real program from `path` for a while.
fn running(path: &Path) -> Child {
    fs::copy(r"C:\Windows\System32\PING.EXE", path).unwrap();
    Command::new(path)
        .args(["-n", "60", "127.0.0.1"])
        .current_dir(r"C:\Windows\System32")
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn stop(mut p: Child) {
    p.kill().unwrap();
    p.wait().unwrap();
}

#[test]
fn install_update_repair_remove() {
    let r = rig();
    assert_eq!(r.state(), None);
    assert_eq!(r.install("1.0.0").unwrap(), Outcome::default());
    r.is_whole("1.0.0");
    assert_eq!(r.install("1.1.0").unwrap(), Outcome::default());
    r.is_whole("1.1.0");
    // A damaged and a missing file.
    fs::write(r.app("karasu-test.exe"), "broken").unwrap();
    fs::remove_file(r.app("docs/read me.txt")).unwrap();
    assert!(!r.state().unwrap().whole);
    assert_eq!(r.install("1.1.0").unwrap(), Outcome::default());
    r.is_whole("1.1.0");
    r.used();
    assert_eq!(r.remove(false).unwrap(), Outcome::default());
    r.nothing_left();
    assert_eq!(r.remove(false), Err(Stop::NotInstalled));
    r.nothing_left();
}

#[test]
fn the_installed_setup_repairs_without_replacing_itself() {
    let r = rig();
    r.install("1.0.0").unwrap();
    fs::write(r.app("karasu-test.exe"), "broken").unwrap();
    let kept = fs::read(r.setup("karasu-test/package.bin")).unwrap();
    install(&r.job(&go), &Source { package: &kept, setup: None }).unwrap();
    r.is_whole("1.0.0");
}

#[test]
fn an_older_version_is_refused() {
    let r = rig();
    r.install("1.1.0").unwrap();
    let before = r.all();
    assert_eq!(r.install("1.0.0"), Err(Stop::Newer { installed: "1.1.0".into() }));
    assert_eq!(r.install("1.1.0-trial"), Err(Stop::Newer { installed: "1.1.0".into() }));
    assert_eq!(r.all(), before);
}

#[test]
fn a_damaged_package_changes_nothing() {
    let r = rig();
    r.install("1.0.0").unwrap();
    let before = r.all();
    let mut bytes = package("1.1.0");
    let last = bytes.len() - 5;
    bytes[last] ^= 1;
    let done = install(&r.job(&go), &Source { package: &bytes, setup: Some(b"x") });
    assert!(matches!(done, Err(Stop::Damaged(_))), "{done:?}");
    assert_eq!(r.all(), before);
}

/// Prepare, then fail or cut off at every step in turn. `check` gets whether the step was hit.
#[allow(clippy::type_complexity)]
fn at_every_step(prepare: &dyn Fn(&Rig), work: &dyn Fn(&Rig, &dyn Fn(&str) -> std::io::Result<()>) -> Result<Outcome, Stop>, check: &dyn Fn(&Rig, &str, bool, Option<Result<Outcome, Stop>>, &(Tree, String))) {
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = catch_unwind(AssertUnwindSafe(|| {
        for cut in [false, true] {
            for n in 0.. {
                let r = rig();
                prepare(&r);
                let before = r.all();
                let count = Cell::new(0);
                let hit = std::cell::RefCell::new(None);
                let step = |name: &str| {
                    let i = count.replace(count.get() + 1);
                    if i != n {
                        return Ok(());
                    }
                    hit.replace(Some(name.to_string()));
                    if cut {
                        panic!("cut off");
                    }
                    Err(std::io::Error::other("made to fail"))
                };
                let done = catch_unwind(AssertUnwindSafe(|| work(&r, &step))).ok();
                let Some(name) = hit.into_inner() else {
                    assert!(n > 3, "only {n} steps");
                    break;
                };
                check(&r, &name, cut, done, &before);
            }
        }
    }));
    std::panic::set_hook(quiet);
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}

#[test]
fn a_first_installation_that_fails_or_is_cut_off_leaves_nothing() {
    at_every_step(&|_| {}, &|r, step| r.install_with("1.0.0", step), &|r, name, cut, done, before| {
        if name == "clean up" {
            r.install("1.0.0").unwrap();
            r.is_whole("1.0.0");
            return;
        }
        if !cut {
            assert!(matches!(done, Some(Err(Stop::Failed { .. }))), "{name}: {done:?}");
            assert_eq!(&r.all(), before, "{name}");
        }
        // Whatever happened, installing and removing work afterwards.
        r.install("1.1.0").unwrap();
        r.is_whole("1.1.0");
        r.remove(false).unwrap();
        r.nothing_left();
    });
}

#[test]
fn an_update_that_fails_or_is_cut_off_leads_back_to_the_old_version() {
    let prepare = |r: &Rig| {
        r.install("1.0.0").unwrap();
        r.used();
        r.write(r.app("mine.txt"), "mine");
    };
    at_every_step(&prepare, &|r, step| r.install_with("1.1.0", step), &|r, name, cut, done, before| {
        if name == "clean up" {
            // Committed: the new version stays, and the next setup clears away the rest.
            let again = r.install("1.1.0").unwrap();
            assert!(again.notes.iter().all(|n| matches!(n, Note::Unknown(_))), "{again:?}");
            r.is_whole("1.1.0");
        } else if !cut {
            assert!(matches!(done, Some(Err(Stop::Failed { .. }))), "{name}: {done:?}");
            assert_eq!(&r.all(), before, "{name}");
        } else {
            // The next setup goes back first. This one fails at once afterwards.
            let first = Cell::new(true);
            let fail = |n: &str| {
                if n == "stage the app" && first.replace(false) {
                    return Err(std::io::Error::other("enough"));
                }
                Ok(())
            };
            assert!(r.install_with("1.1.0", &fail).is_err());
            assert_eq!(&r.all(), before, "{name}");
        }
        assert_eq!(fs::read_to_string(r.app("mine.txt")).unwrap(), "mine", "{name}");
        assert_eq!(fs::read_to_string(r.data("config.toml")).unwrap(), "config.toml");
    });
}

#[test]
fn going_back_can_itself_be_cut_off() {
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    for n in 0..6 {
        let r = rig();
        r.install("1.0.0").unwrap();
        let before = r.all();
        let cut = |at: &'static str| move |name: &str| if name == at { panic!("cut off") } else { Ok(()) };
        let first = catch_unwind(AssertUnwindSafe(|| r.install_with("1.1.0", &cut("commit"))));
        assert!(first.is_err());
        // Now the n-th step of going back.
        let count = Cell::new(0);
        let step = |_: &str| if count.replace(count.get() + 1) == n { panic!("cut off") } else { Ok(()) };
        let _ = catch_unwind(AssertUnwindSafe(|| r.install_with("1.1.0", &step)));
        let fail = |n: &str| if n == "stage the app" { Err(std::io::Error::other("x")) } else { Ok(()) };
        assert!(r.install_with("1.1.0", &fail).is_err());
        assert_eq!(r.all(), before, "{n}");
    }
    std::panic::set_hook(quiet);
}

#[test]
fn a_removal_that_is_cut_off_can_be_finished() {
    let prepare = |r: &Rig| {
        r.install("1.0.0").unwrap();
        r.used();
    };
    at_every_step(&prepare, &|r, step| remove(&r.job(step), ID, None, false), &|r, name, _, done, _| {
        if !matches!(done, Some(Ok(Outcome { partial: false, .. }))) {
            // Still in Windows' list, so it can be started again.
            assert!(r.system.entry("Karasu.karasu-test").unwrap().is_some(), "{name}");
            assert!(r.setup("karasu-test/setup.exe").exists(), "{name}");
            r.remove(false).unwrap();
        }
        r.nothing_left();
    });
}

#[test]
fn an_open_app_is_not_touched() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    let before = r.all().1;
    // As 26.12.2 holds it: without sharing the right to delete.
    let lock = File::options().read(true).write(true).share_mode(3).open(r.data("instance/app.lock")).unwrap();
    lock.lock().unwrap();
    assert_eq!(r.install("1.1.0"), Err(Stop::AppOpen));
    assert_eq!(r.remove(false), Err(Stop::AppOpen));
    lock.unlock().unwrap();
    // Open but not locked, the way a virus scanner may look at it.
    assert_eq!(r.all().1, before);
    drop(lock);
    r.is_whole("1.0.0");
    r.install("1.1.0").unwrap();
    r.is_whole("1.1.0");
}

#[test]
fn a_running_program_without_a_lock_is_noticed() {
    let r = rig();
    r.install("1.0.0").unwrap();
    let p = running(&r.app("karasu-test.exe"));
    let before = r.tree();
    let (a, b) = (r.install("1.1.0"), r.remove(false));
    let same = r.tree() == before;
    stop(p);
    assert_eq!((a, b, same), (Err(Stop::AppOpen), Err(Stop::AppOpen), true));
    r.install("1.1.0").unwrap();
    r.is_whole("1.1.0");
}

#[test]
fn a_program_started_at_the_last_moment_brings_the_old_version_back() {
    let r = rig();
    r.install("1.0.0").unwrap();
    let p = std::cell::RefCell::new(None);
    let start = |n: &str| {
        if n == "move the old app aside" {
            p.replace(Some(running(&r.app("karasu-test.exe"))));
        }
        Ok(())
    };
    let done = r.install_with("1.1.0", &start);
    stop(p.take().unwrap());
    assert_eq!(done, Err(Stop::AppOpen));
    assert_eq!(r.state().unwrap().version, "1.0.0");
    assert!(!r.setup("state").exists());
}

#[test]
fn a_program_that_holds_our_files_stops_the_work_but_breaks_nothing() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    let before = r.all().1;
    for f in ["karasu-test.exe", "docs/read me.txt"] {
        let held = File::options().read(true).share_mode(1).open(r.app(f)).unwrap();
        assert!(r.install("1.1.0").is_err(), "{f}");
        assert_eq!(r.all().1, before);
        drop(held);
        r.is_whole("1.0.0");
    }
    // A removal does the rest and stays in the list until the file is free.
    for f in [r.app("docs/read me.txt"), r.data("cache.toml"), r.data("config.toml")] {
        let held = File::options().read(true).share_mode(1).open(&f).unwrap();
        let out = r.remove(false).unwrap();
        assert!(out.partial && out.notes == [Note::InUse(f.clone())], "{out:?}");
        assert!(r.system.entry("Karasu.karasu-test").unwrap().is_some());
        drop(held);
        assert_eq!(r.remove(false).unwrap(), Outcome::default());
        r.nothing_left();
        r.install("1.0.0").unwrap();
        r.used();
    }
}

#[test]
fn kept_settings_are_all_that_stays() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    assert_eq!(r.remove(true).unwrap(), Outcome { kept: true, ..Outcome::default() });
    let left: Vec<_> = r.tree().into_iter().filter(|(_, v)| v.is_some()).map(|(p, _)| p).collect();
    assert_eq!(left, [r.data("config.toml")]);
    r.install("1.0.0").unwrap();
    assert_eq!(fs::read_to_string(r.data("config.toml")).unwrap(), "config.toml");
}

#[test]
fn what_is_not_ours_stays_and_is_named() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    let strange = [
        r.write(r.app("mine.txt"), "mine"),
        r.write(r.data("notes.txt"), "mine"),
        r.write(r.data("logs/app.log.txt"), "mine"),
    ];
    let folder = r.write(r.data("bin/folder/driver.sys"), "mine");
    let out = r.remove(false).unwrap();
    assert!(!out.partial);
    let mut named: Vec<_> = out.notes.iter().map(|n| match n {
        Note::Unknown(p) => p.clone(),
        other => panic!("{other:?}"),
    }).collect();
    named.sort();
    let mut want = strange.to_vec();
    want.push(folder.parent().unwrap().into());
    want.sort();
    assert_eq!(named, want);
    let files: Vec<_> = r.tree().into_iter().filter(|(_, v)| v.is_some()).map(|(p, _)| p).collect();
    let mut want = strange.to_vec();
    want.push(folder);
    want.sort();
    assert_eq!(files, want);
    // Installing over what stayed works and keeps it.
    r.install("1.0.0").unwrap();
    assert_eq!(fs::read_to_string(&strange[0]).unwrap(), "mine");
    r.is_whole("1.0.0");
}

#[test]
fn a_link_in_our_place_ends_it() {
    for which in 0..8 {
        let r = rig();
        let outside = r.dir.path().join("outside");
        for f in ["karasu-test.exe", "config.toml", "cache.toml", "app.log.2026-12-23", "app.lock"] {
            r.write(outside.join(f), "keep");
        }
        r.install("1.0.0").unwrap();
        r.used();
        r.write(r.places.program_files.join("KarasuTest/karasu-test.exe"), "x");
        let at = match which {
            0 => r.data(""),
            1 => r.data("logs"),
            2 => r.data("cache.toml"),
            3 => r.places.program_files.join("KarasuTest"),
            4 => r.app(""),
            5 => r.setup("karasu-test"),
            6 => r.places.start_menu.join("Karasu"),
            _ => r.data("instance"),
        };
        let at = at.components().collect::<PathBuf>();
        if at.is_dir() { fs::remove_dir_all(&at).unwrap() } else { fs::remove_file(&at).unwrap() }
        junction(&at, &outside);
        let before = r.tree();
        assert_eq!(r.remove(false), Err(Stop::Link(at.clone())), "{which}");
        assert_eq!(r.tree(), before, "{which}");
        if (4..=6).contains(&which) {
            assert_eq!(r.install("1.1.0"), Err(Stop::Link(at)), "{which}");
        }
        assert_eq!(tree(&outside).len(), 5, "{which}");
        assert!(tree(&outside).values().all(|v| v.as_deref() == Some(b"keep")));
    }
}

#[test]
fn a_link_that_comes_late_is_not_followed() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    let outside = r.dir.path().join("outside");
    r.write(outside.join("read me.txt"), "keep");
    let late = |n: &str| {
        if n == "delete the app" {
            fs::remove_dir_all(r.app("docs"))?;
            junction(&r.app("docs"), &outside);
            fs::remove_file(r.data("config.toml")).ok();
        }
        Ok(())
    };
    let out = remove(&r.job(&late), ID, None, true).unwrap();
    assert!(outside.join("read me.txt").exists());
    assert_eq!(out.notes.len(), 1, "{out:?}");
}

#[test]
fn the_start_with_windows_of_an_old_version_is_taken_over() {
    let r = rig();
    let old = r.write(r.places.program_files.join("KarasuTest").join("karasu-test.exe"), "26.12.2");
    let d = definition("1.0.0");
    r.system.create_task("Karasu Test", &task_xml(&d, &old, SID), Path::new("")).unwrap();
    assert_eq!(r.install("1.0.0").unwrap(), Outcome::default());
    let xml = r.system.task("Karasu Test").unwrap().unwrap();
    assert!(xml.contains(&format!("<Command>{}</Command>", r.app("karasu-test.exe").display())));
    assert_eq!(xml.matches(SID).count(), 2);
    assert!(!old.parent().unwrap().exists());
    r.remove(false).unwrap();
    r.nothing_left();
}

#[test]
fn a_task_that_cannot_be_read_for_sure_keeps_the_old_version() {
    let r = rig();
    let old = r.write(r.places.program_files.join("KarasuTest").join("karasu-test.exe"), "26.12.2");
    let d = definition("1.0.0");
    r.system.create_task("Karasu Test", &task_xml(&d, &old, "PC\\someone"), Path::new("")).unwrap();
    assert_eq!(r.install("1.0.0").unwrap().notes, [Note::StartsOld]);
    assert!(old.exists() && r.system.task("Karasu Test").unwrap().unwrap().contains("someone"));
}

#[test]
fn a_task_of_somebody_else_stays() {
    let r = rig();
    let d = definition("1.0.0");
    let other = task_xml(&d, Path::new(r"C:\Other\karasu-test.exe"), SID);
    r.system.create_task("Karasu Test", &other, Path::new("")).unwrap();
    r.install("1.0.0").unwrap();
    r.remove(false).unwrap();
    assert_eq!(r.system.task("Karasu Test").unwrap(), Some(other));
}

#[test]
fn a_loaded_driver_waits_for_the_restart_and_a_new_installation_does_not_lose_its_own() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    fs::copy(r"C:\Windows\System32\PING.EXE", r.data("bin/driver.sys")).unwrap();
    // A running program stands in for the loaded driver: it can be moved but not deleted.
    let p = Command::new(r.data("bin/driver.sys"))
        .args(["-n", "60", "127.0.0.1"])
        .current_dir(r"C:\Windows\System32")
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let out = r.remove(false);
    let asked = fs::read_to_string(r.system.folder.join("at-restart.txt")).unwrap_or_default();
    let left: Vec<_> = r.tree().into_iter().filter(|(_, v)| v.is_some()).map(|(p, _)| p).collect();
    // Installed and removed once more before the restart.
    r.install("1.0.0").unwrap();
    let again = r.remove(false);
    stop(p);
    let (out, again) = (out.unwrap(), again.unwrap());
    let [Note::AtRestart(moved)] = &again.notes[..] else { panic!("{again:?}") };
    let name = moved.file_name().unwrap().to_str().unwrap();
    assert_eq!(name.matches(".old-").count(), 1, "{name}");
    assert!(moved.exists() && again.restart && !again.partial);
    assert!(out.restart && !out.partial, "{out:?}");
    assert_eq!(out.notes, [Note::AtRestart(left[0].clone())]);
    assert_eq!(left.len(), 1);
    let lines: Vec<_> = asked.lines().map(PathBuf::from).collect();
    assert_eq!(lines, [left[0].clone(), r.data("bin"), r.data("").components().collect()]);
    assert!(!lines.contains(&r.data("bin/driver.sys")));
}

#[test]
fn the_running_setup_moves_out_of_the_way() {
    let r = rig();
    r.install("1.0.0").unwrap();
    let p = running(&r.setup("karasu-test/setup.exe"));
    // Updated by a downloaded setup while the installed one is open, then removed by itself.
    let updated = r.install("1.1.0");
    stop(p);
    let updated = updated.unwrap();
    assert!(matches!(&updated.notes[..], [Note::AtRestart(_)]), "{updated:?}");
    r.is_whole("1.1.0");
    let p = running(&r.setup("karasu-test/setup.exe"));
    let out = r.remove(false);
    stop(p);
    let out = out.unwrap();
    assert!(!out.partial && !out.restart, "{out:?}");
    let [Note::AtRestart(own)] = &out.notes[..] else { panic!("{out:?}") };
    assert!(own.exists() && !r.setup("karasu-test").exists());
    let asked = fs::read_to_string(r.system.folder.join("at-restart.txt")).unwrap();
    let base = r.places.program_files.join("Karasu");
    let last: Vec<_> = asked.lines().rev().take(3).map(PathBuf::from).collect();
    assert_eq!(last, [base.clone(), base.join("Setup"), own.clone()]);
    // Before the restart: a new installation, whose files are not on that list.
    r.install("1.1.0").unwrap();
    assert_eq!(r.state().unwrap().version, "1.1.0");
}

#[test]
fn a_second_setup_waits_its_turn() {
    let r = rig();
    let inside = |n: &str| {
        if n == "stage the app" {
            assert_eq!(r.install("1.1.0"), Err(Stop::Busy));
            assert_eq!(r.remove(false), Err(Stop::Busy));
        }
        Ok(())
    };
    r.install_with("1.0.0", &inside).unwrap();
    r.is_whole("1.0.0");
}

#[test]
fn a_lost_list_is_replaced_by_the_one_of_the_setup() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    fs::write(r.setup("karasu-test/installed.json"), "{").unwrap();
    assert_eq!(r.remove(false), Err(Stop::NotInstalled));
    let bytes = package("1.0.0");
    let p = Package::open(&bytes).unwrap();
    remove(&r.job(&go), ID, Some(&p), false).unwrap();
    r.nothing_left();
}
