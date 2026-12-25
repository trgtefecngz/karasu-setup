//! Whole installations and removals in temporary folders, with every step failing once and being
//! cut off once.

use karasu_setup_core::autostart::task_xml;
use karasu_setup_core::definition::{Autostart, Definition, Folder};
use karasu_setup_core::install::{app_is_open, install, repair, state, Source, State};
use karasu_setup_core::open::open;
use karasu_setup_core::package::{build, Package};
use karasu_setup_core::places::Places;
use karasu_setup_core::remove::remove;
use karasu_setup_core::secure::{Also, Rules, RULES};
use karasu_setup_core::system::{Pretend, System};
use karasu_setup_core::{Job, Note, Outcome, Stop};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows_sys::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Threading::CreateMutexW;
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
        open_when_done: false,
        old_mutex: vec![],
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

/// The folder last: it can only be deleted when the registry file in it is closed.
struct Rig {
    system: Pretend,
    places: Places,
    dir: tempfile::TempDir,
}

/// The real rules, with the user of the test in the place of the administrator.
fn rules() -> Rules {
    static ME: std::sync::OnceLock<(String, String, String)> = std::sync::OnceLock::new();
    let (sid, open, private) = ME.get_or_init(|| {
        let out = Command::new(r"C:\Windows\System32\whoami.exe").args(["/user", "/fo", "csv", "/nh"]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let sid = text.trim().trim_matches('"').rsplit('"').next().unwrap().to_string();
        assert!(sid.starts_with("S-1-"), "{text}");
        let with = |rule: &str| format!("{}(A;OICI;FA;;;{sid})", rule.replace("O:BA", &format!("O:{sid}")));
        (sid.clone(), with(RULES.open), with(RULES.private))
    });
    Rules { open, private, also: Also::User(sid), forbidden: RULES.forbidden }
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut places = Places::below(&dir.path().join("pc")).unwrap();
    places.rules = rules();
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
    fn is_whole_apart_from_the_work(&self, version: &str) {
        assert_eq!(self.state(), Some(State { version: version.into(), whole: true }));
    }
    fn nothing_left(&self) {
        let tree = self.tree();
        assert_eq!(tree.len(), 4, "{:#?}", tree.keys());
        assert_eq!(self.system.entry("Karasu.karasu-test").unwrap(), None);
        assert_eq!(self.system.task("Karasu Test").unwrap(), None);
    }
}

fn tree(root: &Path) -> Tree {
    fn walk(dir: &Path, out: &mut Tree) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let t = e.file_type().unwrap();
            // The lock of a setup at work cannot be read.
            out.insert(e.path(), t.is_file().then(|| fs::read(e.path()).unwrap_or_default()));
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

/// Steps after the commit.
const AFTER: [&str; 9] = [
    "delete the old task", "make the new task", "delete a file", "delete the old app", "give a file back",
    "delete the old setup", "leave the setup to the restart", "close the journal", "",
];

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
        if AFTER.contains(&name) {
            r.install("1.0.0").unwrap();
            r.is_whole("1.0.0");
            r.remove(false).unwrap();
            r.nothing_left();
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
        if AFTER.contains(&name) {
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
        if name.starts_with("delete the setup") || name.starts_with("delete a file of the setup") || name == "leave the setup to the restart" {
            // Not in Windows' list any more; a downloaded setup finishes it.
            let bytes = package("1.0.0");
            let p = Package::open(&bytes).unwrap();
            let again = remove(&r.job(&go), ID, Some(&p), false);
            assert!(matches!(again, Ok(_) | Err(Stop::NotInstalled)), "{name}: {again:?}");
        } else if !matches!(done, Some(Ok(Outcome { partial: false, .. }))) {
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
    for which in 0..9 {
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
            8 => r.places.start_menu.clone(),
            _ => r.data("instance"),
        };
        let at = at.components().collect::<PathBuf>();
        if at.is_dir() { fs::remove_dir_all(&at).unwrap() } else { fs::remove_file(&at).unwrap() }
        junction(&at, &outside);
        let before = r.tree();
        if matches!(which, 0 | 1 | 7) {
            // Anybody can make these: left alone, and the rest goes.
            let out = r.remove(false).unwrap();
            assert!(!out.partial && out.notes.contains(&Note::Foreign(at.clone())), "{which} {out:?}");
            assert!(!r.app("").exists() && fs::symlink_metadata(&at).is_ok());
            assert_eq!(tree(&outside).len(), 5, "{which}");
            continue;
        }
        assert_eq!(r.remove(false), Err(Stop::Link(at.clone())), "{which}");
        assert_eq!(r.tree(), before, "{which}");
        if matches!(which, 4 | 5 | 6 | 8) {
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
fn a_task_the_user_switched_off_stays_off() {
    let r = rig();
    let old = r.write(r.places.program_files.join("KarasuTest").join("karasu-test.exe"), "26.12.2");
    let off = "<Settings>\n    <Enabled>false</Enabled>";
    let xml = task_xml(&definition("1.0.0"), &old, SID).replace("<Settings>\n    <Enabled>true</Enabled>", off);
    assert!(xml.contains(off));
    r.system.create_task("Karasu Test", &xml, Path::new("")).unwrap();
    assert_eq!(r.install("1.0.0").unwrap(), Outcome::default());
    let xml = r.system.task("Karasu Test").unwrap().unwrap();
    assert!(xml.contains(off) && xml.contains(&r.app("karasu-test.exe").display().to_string()));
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

#[test]
fn a_folder_somebody_else_made_first_does_not_keep_the_app_here() {
    let r = rig();
    fs::create_dir_all(r.data("")).unwrap();
    let done = Command::new("icacls").arg(r.places.program_data.join("KarasuTest")).args(["/grant", "*S-1-5-32-545:(OI)(CI)W"]).output().unwrap();
    assert!(done.status.success());
    r.install("1.0.0").unwrap();
    r.is_whole("1.0.0");
    r.used();
    let out = r.remove(false).unwrap();
    assert_eq!(out, Outcome { notes: vec![Note::Foreign(r.places.program_data.join("KarasuTest"))], ..Outcome::default() });
    assert!(r.data("cache.toml").exists() && r.data("logs/app.log.2026-12-23").exists());
    assert!(!r.places.program_files.join("Karasu").exists());
}

#[test]
fn our_own_folder_with_wrong_rights_ends_it() {
    let r = rig();
    r.install("1.0.0").unwrap();
    let base = r.places.program_files.join("Karasu");
    let done = Command::new("icacls").arg(&base).args(["/grant", "*S-1-5-32-545:(OI)(CI)W"]).output().unwrap();
    assert!(done.status.success());
    let before = r.all();
    assert_eq!(r.install("1.1.0"), Err(Stop::Untrusted(base.clone())));
    assert_eq!(r.remove(false), Err(Stop::Untrusted(base)));
    assert_eq!(r.all(), before);
}

#[test]
fn a_held_file_of_the_old_version_strands_nothing() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.write(r.app("old/mine.txt"), "mine");
    r.write(r.app("docs/deep/mine.txt"), "mine");
    let held = std::cell::RefCell::new(None);
    let hold = |n: &str| {
        if n == "delete the old app" {
            let old = r.tree().into_keys().find(|p| p.ends_with("old/gone.txt")).unwrap();
            held.replace(Some(File::options().read(true).share_mode(1).open(old).unwrap()));
        }
        Ok(())
    };
    let out = r.install_with("1.1.0", &hold).unwrap();
    assert!(out.notes.iter().any(|n| matches!(n, Note::InUse(p) if p.ends_with("old/gone.txt"))), "{out:?}");
    assert_eq!(out.notes.len(), 3, "{out:?}");
    for f in ["old/mine.txt", "docs/deep/mine.txt"] {
        assert_eq!(fs::read_to_string(r.app(f)).unwrap(), "mine");
    }
    // As long as it is held nothing new is begun, and the app works.
    assert!(matches!(r.install("1.1.0"), Err(Stop::Failed { .. })));
    assert_eq!(r.state(), Some(State { version: "1.1.0".into(), whole: true }));
    held.take();
    r.install("1.1.0").unwrap();
    assert!(!r.setup("state").exists());
}

#[test]
fn start_with_windows_survives_every_cut() {
    let prepare = |r: &Rig| {
        let old = r.write(r.places.program_files.join("KarasuTest").join("karasu-test.exe"), "26.12.2");
        r.system.create_task("Karasu Test", &task_xml(&definition("1.0.0"), &old, SID), Path::new("")).unwrap();
    };
    at_every_step(&prepare, &|r, step| r.install_with("1.0.0", step), &|r, name, cut, _, _| {
        let old = r.places.program_files.join("KarasuTest").join("karasu-test.exe");
        let command = |p: &Path| format!("<Command>{}</Command>", p.display());
        if !cut {
            // There is always a task, and what it starts is there.
            let xml = r.system.task("Karasu Test").unwrap().expect(name);
            let new = r.app("karasu-test.exe");
            assert!(xml.contains(&command(&old)) && old.exists() || xml.contains(&command(&new)) && new.exists(), "{name}");
        }
        r.install("1.0.0").unwrap();
        r.is_whole("1.0.0");
        let xml = r.system.task("Karasu Test").unwrap().expect(name);
        assert!(xml.contains(&command(&r.app("karasu-test.exe"))) && xml.contains(SID), "{name}");
        assert!(!old.exists(), "{name}");
    });
}

fn cut_at(r: &Rig, version: &str, at: &str) {
    let quiet = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let step = |n: &str| if n == at { panic!("cut off") } else { Ok(()) };
    let done = catch_unwind(AssertUnwindSafe(|| r.install_with(version, &step)));
    std::panic::set_hook(quiet);
    assert!(done.is_err());
}

/// As after a power cut: the user opens the setup from Windows' list, which is the new one.
#[test]
fn the_kept_setup_of_a_cut_installation_does_not_get_stuck() {
    let new = package("1.1.0");
    for (before, removing) in [(false, false), (false, true), (true, false), (true, true)] {
        let r = rig();
        if before {
            r.install("1.0.0").unwrap();
        }
        cut_at(&r, "1.1.0", "write the shortcut");
        // It says what there will be, not what lies there.
        assert_eq!(r.state().map(|s| s.version), before.then(|| "1.0.0".to_string()));
        let p = running(&r.setup("karasu-test/setup.exe"));
        let done = catch_unwind(AssertUnwindSafe(|| {
            if removing {
                remove(&r.job(&go), ID, Some(&Package::open(&new).unwrap()), false)
            } else {
                repair(&r.job(&go), &Source { package: &new, setup: None })
            }
        }));
        stop(p);
        let done = done.unwrap();
        match (before, removing) {
            (false, _) => assert_eq!(done, Err(Stop::NotInstalled)),
            (true, true) => assert!(!done.unwrap().partial),
            (true, false) => {
                assert!(matches!(&done, Err(Stop::Failed { why, .. }) if why.contains("1.0.0 is back")), "{done:?}");
                assert_eq!(r.state(), Some(State { version: "1.0.0".into(), whole: true }));
            }
        }
        assert_eq!(r.system.entry("Karasu.karasu-test").unwrap().is_some(), before && !removing);
        // The downloaded one goes on from there.
        r.install("1.1.0").unwrap();
        r.is_whole("1.1.0");
    }
}

#[test]
fn after_a_cut_the_downloaded_setup_does_not_offer_what_it_cannot_do() {
    let r = rig();
    cut_at(&r, "1.0.0", "commit");
    assert_eq!(r.state(), None, "a first installation, not a repair");
    r.install("1.0.0").unwrap();
    r.is_whole("1.0.0");
    // Only new files beside the old ones: the installed version is the old one, and whole.
    cut_at(&r, "1.1.0", "stage the setup");
    r.is_whole_apart_from_the_work("1.0.0");
}

/// A file that is not ours keeps the folder of the setup there, but not the setup in it.
#[test]
fn a_folder_without_the_setup_is_no_installation() {
    let r = rig();
    cut_at(&r, "1.1.0", "write the shortcut");
    let note = r.write(r.setup("karasu-test/note.txt"), "mine");
    let done = repair(&r.job(&go), &Source { package: &package("1.1.0"), setup: None });
    assert_eq!((done, r.state()), (Err(Stop::NotInstalled), None));
    assert_eq!(fs::read_to_string(note).unwrap(), "mine");
    r.install("1.1.0").unwrap();
    assert!(r.state().unwrap().whole);
}

#[test]
fn a_kept_package_that_does_not_fit_its_list_is_not_used() {
    let r = rig();
    r.install("1.0.0").unwrap();
    let mut other = definition("1.0.0");
    other.publisher = "Jarasu".into();
    let files = [
        ("karasu-test.exe".to_string(), b"app 1.0.0".to_vec()),
        ("docs/read me.txt".to_string(), b"text 1.0.0".to_vec()),
        ("old/gone.txt".to_string(), b"old".to_vec()),
    ];
    let changed = build(other, &files).unwrap();
    let before = r.all();
    let done = repair(&r.job(&go), &Source { package: &changed, setup: None });
    assert!(matches!(done, Err(Stop::Damaged(_))), "{done:?}");
    assert_eq!(r.all(), before);
    // It can still be removed: that goes by the list.
    remove(&r.job(&go), ID, Some(&Package::open(&changed).unwrap()), false).unwrap();
    r.nothing_left();
}

#[test]
fn a_task_nobody_can_read_does_not_keep_the_app_here() {
    let r = rig();
    r.install("1.0.0").unwrap();
    let deaf = Deaf(&r.system, Cell::new(true));
    let out = remove(&Job { places: &r.places, system: &deaf, before: &go }, ID, None, false).unwrap();
    assert_eq!(out, Outcome { notes: vec![Note::TaskUnread("Karasu Test".into())], ..Outcome::default() });
    r.nothing_left();
}

#[test]
fn a_journal_nobody_can_read_is_put_aside() {
    for removing in [false, true] {
        let r = rig();
        r.install("1.0.0").unwrap();
        cut_at(&r, "1.1.0", "move the new app in");
        fs::write(r.setup("state/karasu-test/journal.json"), "{\"for").unwrap();
        let out = if removing { r.remove(false) } else { r.install("1.1.0") }.unwrap();
        let [Note::Stays(aside)] = &out.notes[..] else { panic!("{out:?}") };
        // The old version is still in there.
        assert!(tree(aside).keys().any(|p| p.ends_with("karasu-test.exe")));
        if removing {
            assert!(!out.partial && r.system.entry("Karasu.karasu-test").unwrap().is_none());
        } else {
            assert_eq!(r.state(), Some(State { version: "1.1.0".into(), whole: true }));
        }
    }
}

#[test]
fn what_a_newer_setup_wrote_is_left_to_it() {
    let r = rig();
    r.install("1.0.0").unwrap();
    let list = r.setup("karasu-test/installed.json");
    let text = fs::read_to_string(&list).unwrap();
    fs::write(&list, text.replace("\"format\": 1", "\"format\": 2, \"more\": 1").replace("1.0.0", "3.0.0")).unwrap();
    let before = r.all();
    assert_eq!(r.install("1.1.0"), Err(Stop::Newer { installed: "3.0.0".into() }));
    assert_eq!(r.all(), before);
    fs::write(&list, text).unwrap();
    cut_at(&r, "1.1.0", "move the new app in");
    let journal = r.setup("state/karasu-test/journal.json");
    let text = fs::read_to_string(&journal).unwrap();
    fs::write(&journal, text.replacen("\"format\":1", "\"format\":2", 1)).unwrap();
    assert!(matches!(r.install("1.1.0"), Err(Stop::Unfinished { .. })));
    fs::write(&journal, text).unwrap();
    r.install("1.1.0").unwrap();
    r.is_whole("1.1.0");
}

#[test]
fn halfway_is_never_called_as_before() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    cut_at(&r, "1.1.0", "move the new setup in");
    let lock = r.data("instance/app.lock");
    let mut rights = fs::metadata(&lock).unwrap().permissions();
    rights.set_readonly(true);
    fs::set_permissions(&lock, rights.clone()).unwrap();
    let done = r.install("1.1.0");
    assert!(matches!(done, Err(Stop::Unfinished { .. })), "{done:?}");
    #[allow(clippy::permissions_set_readonly_false)]
    rights.set_readonly(false);
    fs::set_permissions(&lock, rights).unwrap();
    // Repairing goes back first and then sees another version.
    let bytes = package("1.1.0");
    let source = Source { package: &bytes, setup: Some(b"setup 1.1.0") };
    assert_eq!(karasu_setup_core::install::repair(&r.job(&go), &source), Err(Stop::NotInstalled));
    r.is_whole("1.0.0");
}

#[test]
fn the_installed_setup_writes_its_lost_list_anew() {
    let r = rig();
    r.install("1.0.0").unwrap();
    fs::write(r.setup("karasu-test/installed.json"), "{").unwrap();
    assert_eq!(r.state(), None);
    let bytes = package("1.0.0");
    repair(&r.job(&go), &Source { package: &bytes, setup: None }).unwrap();
    r.is_whole("1.0.0");
}

fn icacls(path: &Path, args: &[&str]) {
    let done = Command::new("icacls").arg(path).args(args).output().unwrap();
    assert!(done.status.success());
}

#[test]
fn a_folder_that_keeps_us_out_does_not_keep_the_app_here() {
    let r = rig();
    let data = r.places.program_data.join("KarasuTest");
    fs::create_dir(&data).unwrap();
    let Also::User(me) = r.places.rules.also else { panic!() };
    icacls(&data, &["/deny", &format!("*{me}:(OI)(CI)(RD,RC)")]);
    let all = (|| {
        let a = r.install("1.0.0")?;
        let b = r.install("1.1.0")?;
        r.remove(false).map(|c| (a, b, c))
    })();
    icacls(&data, &["/remove:d", &format!("*{me}")]);
    let (a, b, c) = all.unwrap();
    assert_eq!((a, b), (Outcome::default(), Outcome::default()));
    assert_eq!(c, Outcome { notes: vec![Note::Foreign(data)], ..Outcome::default() });
    assert!(!r.places.program_files.join("Karasu").exists());
}

#[test]
fn strange_things_among_our_files_never_block_the_next_setup() {
    let r = rig();
    r.install("1.0.0").unwrap();
    // In the folder of the setup, a folder with the name of a file, and what a cut leaves behind.
    r.write(r.setup("karasu-test/mine.txt"), "mine");
    r.write(r.setup("karasu-test/installed.json.new"), "half");
    fs::remove_file(r.app("old/gone.txt")).unwrap();
    r.write(r.app("old/gone.txt/mine.txt"), "mine");
    let out = r.install("1.1.0").unwrap();
    let mut notes = out.notes.clone();
    notes.sort_by_key(|n| format!("{n:?}"));
    let mut want = [Note::Unknown(r.setup("karasu-test/mine.txt")), Note::Unknown(r.app("old/gone.txt/mine.txt"))];
    want.sort_by_key(|n| format!("{n:?}"));
    assert_eq!(notes, want);
    assert!(!r.setup("state").exists());
    for f in [r.setup("karasu-test/mine.txt"), r.app("old/gone.txt/mine.txt")] {
        assert_eq!(fs::read_to_string(f).unwrap(), "mine");
    }
    r.install("1.1.0").unwrap();
    let out = r.remove(false).unwrap();
    assert!(!out.partial && out.notes.contains(&Note::Unknown(r.setup("karasu-test/mine.txt"))), "{out:?}");
    assert!(r.setup("karasu-test/mine.txt").exists() && r.app("old/gone.txt/mine.txt").exists());
    assert_eq!(r.remove(false).unwrap_err(), Stop::NotInstalled);
}

#[test]
fn a_file_put_into_the_new_version_before_it_is_taken_back_is_kept() {
    for first in [false, true] {
        let r = rig();
        if !first {
            r.install("1.0.0").unwrap();
        }
        cut_at(&r, "1.1.0", "write the shortcut");
        r.write(r.app("mine.txt"), "mine");
        r.install("1.1.0").unwrap();
        assert_eq!(fs::read_to_string(r.app("mine.txt")).unwrap(), "mine");
        r.is_whole("1.1.0");
    }
}

#[test]
fn a_missing_folder_is_no_way_into_another_one() {
    let r = rig();
    r.install("1.0.0").unwrap();
    let outside = r.dir.path().join("outside");
    let theirs = r.write(outside.join("bin/driver.sys"), "keep");
    let data = r.places.program_data.join("KarasuTest");
    assert!(!data.exists());
    // Whenever the link comes, nothing behind it is touched.
    at_every_link(&r, &outside, &data, &theirs);
}

/// Remove again and again, with a link that appears before one step after the other.
fn at_every_link(r: &Rig, outside: &Path, data: &Path, theirs: &Path) {
    for n in 0.. {
        let count = Cell::new(0);
        let late = |_: &str| {
            if count.replace(count.get() + 1) == n {
                junction(data, outside);
            }
            Ok(())
        };
        remove(&r.job(&late), ID, None, false).unwrap();
        assert_eq!(fs::read_to_string(theirs).unwrap(), "keep", "{n}");
        if count.get() <= n {
            assert!(n > 2);
            break;
        }
        fs::remove_dir(data).unwrap();
        r.install("1.0.0").unwrap();
    }
}

/// The task cannot be asked for as long as `deaf` says so.
struct Deaf<'a>(&'a Pretend, Cell<bool>);

impl System for Deaf<'_> {
    fn entry(&self, key: &str) -> std::io::Result<Option<karasu_setup_core::system::Values>> { self.0.entry(key) }
    fn set_entry(&self, key: &str, v: &karasu_setup_core::system::Values) -> std::io::Result<()> { self.0.set_entry(key, v) }
    fn delete_entry(&self, key: &str) -> std::io::Result<()> { self.0.delete_entry(key) }
    fn task(&self, name: &str) -> std::io::Result<Option<String>> {
        if self.1.get() { Err(std::io::Error::other("deaf")) } else { self.0.task(name) }
    }
    fn delete_task(&self, name: &str) -> std::io::Result<()> { self.0.delete_task(name) }
    fn create_task(&self, name: &str, xml: &str, s: &Path) -> std::io::Result<()> { self.0.create_task(name, xml, s) }
    fn delete_at_restart(&self, p: &Path) -> std::io::Result<()> { self.0.delete_at_restart(p) }
}

#[test]
fn a_task_still_to_be_made_is_not_forgotten() {
    for removing in [false, true] {
        let r = rig();
        let old = r.write(r.places.program_files.join("KarasuTest").join("karasu-test.exe"), "26.12.2");
        r.system.create_task("Karasu Test", &task_xml(&definition("1.0.0"), &old, SID), Path::new("")).unwrap();
        cut_at(&r, "1.0.0", "make the new task");
        assert_eq!(r.system.task("Karasu Test").unwrap(), None);
        let deaf = Deaf(&r.system, Cell::new(true));
        let bytes = package("1.1.0");
        let source = Source { package: &bytes, setup: Some(b"setup 1.1.0") };
        let job = Job { places: &r.places, system: &deaf, before: &go };
        // Twice without an answer, the second time also failing in between.
        let out = install(&job, &source).unwrap();
        assert!(out.notes.contains(&Note::StartLost) && old.exists(), "{out:?}");
        let fail = |n: &str| if n == "commit" { Err(std::io::Error::other("x")) } else { Ok(()) };
        assert!(install(&Job { places: &r.places, system: &deaf, before: &fail }, &source).is_err());
        deaf.1.set(false);
        // A removal that does not begin forgets nothing either.
        r.write(r.data("instance/app.lock"), "");
        let lock = File::open(r.data("instance/app.lock")).unwrap();
        lock.lock().unwrap();
        assert_eq!(remove(&job, ID, None, false), Err(Stop::AppOpen));
        drop(lock);
        if removing {
            remove(&job, ID, None, false).unwrap();
            r.nothing_left();
            continue;
        }
        install(&job, &source).unwrap();
        r.is_whole("1.1.0");
        let xml = r.system.task("Karasu Test").unwrap().unwrap();
        assert!(xml.contains(SID) && xml.contains(&r.app("karasu-test.exe").display().to_string()));
        assert!(!old.exists());
    }
}

#[test]
fn a_held_journal_is_halfway_too() {
    let r = rig();
    r.install("1.0.0").unwrap();
    cut_at(&r, "1.1.0", "move the new app in");
    let held = File::options().read(true).share_mode(0).open(r.setup("state/karasu-test/journal.json")).unwrap();
    assert!(matches!(r.install("1.1.0"), Err(Stop::Unfinished { .. })));
    assert!(matches!(r.remove(false), Err(Stop::Unfinished { .. })));
    drop(held);
    r.install("1.1.0").unwrap();
    r.is_whole("1.1.0");
}

/// The hash of the fake program is all that `open` looks at here; `tests/open.rs` runs a real one.
#[test]
fn the_app_is_opened_only_while_it_is_held_and_its_lock_is_free() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    // The lock is there, so the update takes it for the time of its work.
    r.install("1.1.0").unwrap();
    let seen = Cell::new(false);
    let look = |name: &str| {
        assert_eq!(name, "open the app");
        let lock = File::options().read(true).write(true).open(r.data("instance/app.lock")).unwrap();
        lock.try_lock().expect("the setup still holds the lock of the app");
        let exe = r.app("karasu-test.exe");
        assert!(File::options().write(true).open(&exe).is_err(), "it can be written to");
        assert!(fs::rename(&exe, r.app("aside.exe")).is_err(), "it can be moved");
        assert!(fs::remove_file(&exe).is_err(), "it can be deleted");
        assert!(fs::rename(r.app(""), r.places.base().join("aside")).is_err(), "its folder can be moved");
        seen.set(true);
        Err(std::io::Error::other("far enough"))
    };
    assert!(matches!(open(&r.job(&look), ID), Err(Stop::Failed { .. })));
    assert!(seen.get());
}

#[test]
fn a_changed_program_is_not_opened() {
    let r = rig();
    let never = |name: &str| -> std::io::Result<()> { panic!("{name}") };
    assert_eq!(open(&r.job(&never), ID), Err(Stop::NotInstalled));
    r.install("1.0.0").unwrap();
    // The same size.
    fs::write(r.app("karasu-test.exe"), "app 6.6.6").unwrap();
    assert!(matches!(open(&r.job(&never), ID), Err(Stop::Failed { .. })));
    fs::remove_file(r.app("karasu-test.exe")).unwrap();
    assert!(matches!(open(&r.job(&never), ID), Err(Stop::Failed { .. })));
    r.install("1.0.0").unwrap();
    // A link in the place of the folder, with the right file behind it.
    let elsewhere = r.dir.path().join("elsewhere");
    fs::rename(r.app(""), &elsewhere).unwrap();
    junction(&r.places.base().join("Karasu Test"), &elsewhere);
    assert!(matches!(open(&r.job(&never), ID), Err(Stop::Link(_))));
}

#[test]
fn the_key_is_in_neither_the_list_nor_the_journal() {
    let r = rig();
    let mut d = definition("1.0.0");
    d.open_when_done = true;
    d.old_mutex = vec![r"Global\KarasuTest-never".into()];
    let bytes = build(d, &[("karasu-test.exe".into(), b"app 1.0.0".to_vec())]).unwrap();
    assert!(Package::open(&bytes).unwrap().manifest.definition.open_when_done);
    let kept = || {
        let list = fs::read_to_string(r.setup("karasu-test/installed.json")).unwrap();
        assert!(!list.contains("open") && !list.contains("mutex"), "{list}");
        fs::metadata(r.setup("karasu-test/installed.json")).unwrap().modified().unwrap()
    };
    // Also not into the journal of a work that is cut off.
    let cut = |name: &str| {
        if name == "commit" {
            let journal = fs::read_to_string(r.setup("state/karasu-test/journal.json")).unwrap();
            assert!(!journal.contains("open_when") && !journal.contains("open-when") && !journal.contains("mutex"), "{journal}");
        }
        Ok(())
    };
    install(&r.job(&cut), &Source { package: &bytes, setup: Some(b"setup") }).unwrap();
    let first = kept();
    // The installed copy repairs: the list it finds is what it would write.
    let rewrite = |name: &str| {
        assert_ne!(name, "write the list");
        Ok(())
    };
    install(&r.job(&rewrite), &Source { package: &bytes, setup: None }).unwrap();
    assert_eq!(kept(), first);
}

/// A mutex with these rights, as an earlier version holds it.
fn mutex(name: &str, sddl: &str) -> OwnedHandle {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // SAFETY: NUL-terminated texts, a valid out pointer, and a new handle owned by the result.
    unsafe {
        let mut sd = std::ptr::null_mut();
        if !sddl.is_empty() {
            assert!(ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(sddl).as_ptr(), SDDL_REVISION_1, &mut sd, std::ptr::null_mut()) != 0);
        }
        let rights = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd, bInheritHandle: 0 };
        let handle = CreateMutexW(&rights, 0, wide(name).as_ptr());
        assert!(!handle.is_null());
        OwnedHandle::from_raw_handle(handle)
    }
}

/// A package whose definition names the mutex of earlier versions.
fn with_mutex(version: &str, name: &str) -> Vec<u8> {
    let mut d = definition(version);
    d.old_mutex = vec![name.into()];
    build(d, &[("karasu-test.exe".into(), format!("app {version}").into_bytes())]).unwrap()
}

#[test]
fn the_mutex_of_an_earlier_version_means_the_app_is_open() {
    let name = format!(r"Global\KarasuTest-flow-{}", std::process::id());
    // Also one we are not let in to: here only Windows itself is.
    for sddl in ["", "D:(A;;GA;;;SY)"] {
        let r = rig();
        let (one, two) = (with_mutex("1.0.0", &name), with_mutex("1.1.0", &name));
        let brought = Package::open(&two).unwrap();
        let go_on = |bytes: &[u8]| install(&r.job(&go), &Source { package: bytes, setup: Some(b"setup") });
        let held = mutex(&name, sddl);
        assert_eq!(go_on(&one), Err(Stop::AppOpen), "first installation {sddl}");
        assert!(app_is_open(&r.job(&go), &brought.manifest));
        drop(held);
        assert!(!app_is_open(&r.job(&go), &brought.manifest));
        go_on(&one).unwrap();
        let before = r.all();
        let held = mutex(&name, sddl);
        assert_eq!(go_on(&two), Err(Stop::AppOpen), "update {sddl}");
        assert_eq!(repair(&r.job(&go), &Source { package: &one, setup: None }), Err(Stop::AppOpen), "repair {sddl}");
        // The installed setup brings the name in its package.
        let own = Package::open(&one).unwrap();
        assert_eq!(remove(&r.job(&go), ID, Some(&own), false), Err(Stop::AppOpen), "removal {sddl}");
        assert_eq!(r.all(), before);
        drop(held);
        go_on(&two).unwrap();
    }
}

#[test]
fn a_running_program_of_an_earlier_version_means_the_app_is_open() {
    let r = rig();
    let old = r.places.program_files.join("KarasuTest").join("karasu-test.exe");
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    let brought = package("1.1.0");
    let brought = Package::open(&brought).unwrap();
    // It holds no lock and no mutex; the first installation, an update and a repair.
    let p = running(&old);
    let first = (r.install("1.0.0"), app_is_open(&r.job(&go), &brought.manifest));
    stop(p);
    assert_eq!(first, (Err(Stop::AppOpen), true));
    fs::remove_file(&old).unwrap();
    r.install("1.0.0").unwrap();
    fs::create_dir_all(old.parent().unwrap()).unwrap();
    let p = running(&old);
    let before = r.tree();
    let same = package("1.0.0");
    let got = (r.install("1.1.0"), repair(&r.job(&go), &Source { package: &same, setup: None }), app_is_open(&r.job(&go), &brought.manifest));
    let unchanged = r.tree() == before;
    stop(p);
    assert_eq!((got, unchanged), ((Err(Stop::AppOpen), Err(Stop::AppOpen), true), true));
    r.install("1.1.0").unwrap();
    assert!(!old.exists());
}

/// Every outcome here comes from a real installation.
#[test]
fn only_a_wholly_finished_installation_is_offered_to_be_opened() {
    let old_copy = |r: &Rig, user: &str| {
        let old = r.write(r.places.program_files.join("KarasuTest").join("karasu-test.exe"), "26.12.2");
        r.system.create_task("Karasu Test", &task_xml(&definition("1.0.0"), &old, user), Path::new("")).unwrap();
        old
    };
    // Done, with a file of the user's that stays, and with the old installed setup left to the restart.
    let r = rig();
    let out = r.install("1.0.0").unwrap();
    assert!(out.whole(&r.places), "{out:?}");
    r.write(r.app("mine.txt"), "mine");
    let p = running(&r.setup("karasu-test/setup.exe"));
    let out = r.install("1.1.0");
    stop(p);
    let out = out.unwrap();
    assert!(out.notes.iter().any(|n| matches!(n, Note::AtRestart(_))), "{out:?}");
    assert!(out.notes.iter().any(|n| matches!(n, Note::Unknown(_))), "{out:?}");
    assert!(out.whole(&r.places), "{out:?}");

    // A file of the old version is held.
    let r = rig();
    r.install("1.0.0").unwrap();
    let held = std::cell::RefCell::new(None);
    let hold = |n: &str| {
        if n == "delete the old app" {
            let old = r.tree().into_keys().find(|p| p.ends_with("old/gone.txt")).unwrap();
            held.replace(Some(File::options().read(true).share_mode(1).open(old).unwrap()));
        }
        Ok(())
    };
    let out = r.install_with("1.1.0", &hold).unwrap();
    assert!(out.notes.iter().any(|n| matches!(n, Note::InUse(_))), "{out:?}");
    assert!(!out.whole(&r.places), "{out:?}");

    // Windows still starts the old version.
    let r = rig();
    old_copy(&r, "PC\\someone");
    let out = r.install("1.0.0").unwrap();
    assert_eq!(out.notes, [Note::StartsOld]);
    assert!(!out.whole(&r.places));

    // The task cannot be made any more.
    let r = rig();
    old_copy(&r, SID);
    cut_at(&r, "1.0.0", "make the new task");
    let deaf = Deaf(&r.system, Cell::new(true));
    let bytes = package("1.1.0");
    let job = Job { places: &r.places, system: &deaf, before: &go };
    let out = install(&job, &Source { package: &bytes, setup: Some(b"setup") }).unwrap();
    assert!(out.notes.contains(&Note::StartLost), "{out:?}");
    assert!(!out.whole(&r.places));

    // The old copy is in a folder we do not trust, so it stays.
    let r = rig();
    let elsewhere = r.dir.path().join("elsewhere");
    r.write(elsewhere.join("karasu-test.exe"), "26.12.2");
    junction(&r.places.program_files.join("KarasuTest"), &elsewhere);
    let out = r.install("1.0.0").unwrap();
    assert!(out.notes.iter().any(|n| matches!(n, Note::Foreign(_))), "{out:?}");
    assert!(!out.whole(&r.places));
}

#[test]
fn a_folder_the_app_moved_aside_is_named_and_stays() {
    let r = rig();
    r.install("1.0.0").unwrap();
    r.used();
    let aside = r.write(r.places.program_data.join("karasutest.UNTRUSTED-17").join("config.toml"), "theirs");
    let inner = r.write(r.data("bin.untrusted-18").join("driver.sys"), "theirs");
    r.write(r.places.program_data.join("KarasuTestOther.untrusted-1").join("x"), "another app");
    let out = r.remove(false).unwrap();
    let named = |p: &Path| out.notes.iter().any(|n| matches!(n, Note::Foreign(x) | Note::Unknown(x) if x == p));
    assert!(named(aside.parent().unwrap()) && named(inner.parent().unwrap()), "{out:?}");
    assert_eq!(out.notes.len(), 2, "{out:?}");
    assert!(!out.partial);
    assert_eq!(fs::read_to_string(aside).unwrap(), "theirs");
    assert_eq!(fs::read_to_string(inner).unwrap(), "theirs");
}
