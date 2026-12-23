//! A real start of the installed app. Alone in its process, because it cleans the environment as
//! the setup does.

use karasu_setup_core::definition::{Definition, Folder};
use karasu_setup_core::install::{install, Source};
use karasu_setup_core::open::open;
use karasu_setup_core::package::build;
use karasu_setup_core::places::{clean_environment, system_dir, Places};
use karasu_setup_core::system::Pretend;
use karasu_setup_core::Job;
use std::fs;
use std::process::Command;

/// Says what it was started with, and whether it gets its lock.
const APP: &str = r#"
use std::{env, fs};
fn main() {
    let exe = env::current_exe().unwrap();
    let pc = exe.ancestors().nth(4).unwrap();
    let lock = fs::File::options().read(true).write(true)
        .open(pc.join("ProgramData/KarasuTest/instance/app.lock")).unwrap();
    let mut said = format!("locked={}\ncwd={}\nargs={:?}\n", lock.try_lock().is_ok(),
        env::current_dir().unwrap().display(), env::args().collect::<Vec<_>>());
    for (n, v) in env::vars() {
        said.push_str(&format!("env {}={v}\n", n.to_uppercase()));
    }
    fs::write(exe.with_extension("new"), said).unwrap();
    fs::rename(exe.with_extension("new"), exe.with_extension("said")).unwrap();
}
"#;

#[test]
fn the_app_starts_as_an_elevated_start_would_start_it() {
    let dir = tempfile::tempdir().unwrap();
    let (source, built) = (dir.path().join("app.rs"), dir.path().join("app.exe"));
    fs::write(&source, APP).unwrap();
    assert!(Command::new("rustc").arg(&source).arg("-o").arg(&built).status().unwrap().success());
    let definition = Definition {
        id: "karasu-test".into(),
        name: "Karasu Test".into(),
        publisher: "Karasu".into(),
        version: "1.0.0".into(),
        exe: "karasu-test.exe".into(),
        website: None,
        lock: Some("KarasuTest/instance/app.lock".into()),
        open_when_done: true,
        old_mutex: vec![],
        data: ["KarasuTest", "KarasuTest/instance"]
            .map(|f| Folder { folder: f.into(), files: vec!["app.lock".into()], ..Folder::default() })
            .into(),
        old_program: vec![],
        autostart: None,
    };
    let bytes = build(definition, &[("karasu-test.exe".into(), fs::read(&built).unwrap())]).unwrap();
    let places = Places::below(&dir.path().join("pc")).unwrap();
    let system = Pretend::new(&dir.path().join("windows")).unwrap();
    let job = Job { places: &places, system: &system, before: &|_| Ok(()) };
    install(&job, &Source { package: &bytes, setup: Some(b"setup") }).unwrap();
    let lock = places.data("KarasuTest/instance");
    fs::create_dir_all(&lock).unwrap();
    fs::write(lock.join("app.lock"), "").unwrap();

    let of_the_user = |name: &str| std::env::var(name).unwrap();
    let (user, computer, profile) = (of_the_user("USERNAME"), of_the_user("COMPUTERNAME"), of_the_user("USERPROFILE"));
    clean_environment();
    std::env::set_var("KARASU_PLANTED", "only in the setup");
    assert!(open(&job, "karasu-test").unwrap() > 0);

    let app = places.base().join("Karasu Test");
    let said = app.join("karasu-test.said");
    for _ in 0..200 {
        if said.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let said = fs::read_to_string(said).unwrap();
    let line = |start: &str| {
        said.lines().find_map(|l| l.strip_prefix(start)).unwrap_or_else(|| panic!("no {start} in {said}")).to_string()
    };
    assert_eq!(line("locked="), "true", "{said}");
    assert_eq!(line("cwd="), system_dir().display().to_string());
    // Its own name, in one piece, and nothing else.
    assert_eq!(line("args="), format!("{:?}", [app.join("karasu-test.exe").display().to_string()]));
    assert!(line("env USERNAME=").eq_ignore_ascii_case(&user), "{said}");
    assert!(line("env COMPUTERNAME=").eq_ignore_ascii_case(&computer), "{said}");
    assert!(line("env USERPROFILE=").eq_ignore_ascii_case(&profile), "{said}");
    // The folder of the user, not the one the setup has for itself.
    let temp = line("env TEMP=").to_lowercase();
    assert!(temp.starts_with(&profile.to_lowercase()), "{temp}");
    assert!(!said.contains("KARASU_PLANTED"), "{said}");
}
