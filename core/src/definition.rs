//! What belongs to an app. The file lives in the app's own project and is packed into its setup;
//! nothing here is read from the PC except the copy in our protected folder.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Definition {
    /// Never changes; names the app's entry in Windows.
    pub id: String,
    /// The name people see. Also the folder in `Program Files\Karasu`.
    pub name: String,
    pub publisher: String,
    pub version: String,
    /// The program the Start menu opens.
    pub exe: String,
    #[serde(default)]
    pub website: Option<String>,
    /// A file in ProgramData the app keeps locked (`LockFileEx`) for as long as it runs.
    #[serde(default)]
    pub lock: Option<String>,
    /// The finished page offers to open the app. Only for an app that needs administrator rights
    /// itself, because it is started with those of the setup. Read from the package alone and
    /// never written to `installed.json` or the journal, see `Manifest::stored`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open_when_done: bool,
    /// Mutexes that versions from before the lock hold while they run: `Global\Karasu…`. Read
    /// from the package alone, like `open-when-done`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub old_mutex: Vec<String>,
    /// Folders in ProgramData, each parent before the folders in it.
    #[serde(default)]
    pub data: Vec<Folder>,
    /// Folders of earlier versions in Program Files, outside `Karasu`.
    #[serde(default)]
    pub old_program: Vec<Folder>,
    #[serde(default)]
    pub autostart: Option<Autostart>,
}

/// Names in one folder. `#` stands for one digit and `{n}` for one or more.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Folder {
    pub folder: String,
    #[serde(default)]
    pub files: Vec<String>,
    /// Kept when the user wants to keep the settings.
    #[serde(default)]
    pub settings: Vec<String>,
    /// Files Windows itself may hold until it restarts, such as a driver.
    #[serde(default)]
    pub loaded: Vec<String>,
}

/// The scheduled task of the app's "Start with Windows".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Autostart {
    pub task: String,
    #[serde(default)]
    pub arguments: String,
    /// What the task of earlier versions starts, in Program Files.
    #[serde(default)]
    pub old_exe: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Plain,
    Settings,
    Loaded,
    Unknown,
}

/// Can this be a file or folder name, and nothing else?
pub fn safe_name(s: &str) -> bool {
    let stem = s.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
    let device = matches!(&*stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$" | "clock$")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit());
    !s.is_empty()
        && s.len() <= 100
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
        && !s.starts_with([' ', '.'])
        && !s.ends_with([' ', '.'])
        && !device
}

/// A path of safe names with `/` between them.
pub fn safe_path(s: &str) -> bool {
    s.len() <= 160 && s.split('/').all(safe_name)
}

fn pattern_ok(s: &str) -> bool {
    safe_name(&s.replace("{n}", "1").replace('#', "1"))
}

/// Does `name` fit `pattern`? Windows does not tell upper from lower case, so neither do we.
pub fn fits(pattern: &str, name: &str) -> bool {
    fn go(p: &[u8], n: &[u8]) -> bool {
        if let Some(rest) = p.strip_prefix(b"{n}") {
            let digits = n.iter().take_while(|b| b.is_ascii_digit()).count();
            return (1..=digits).any(|d| go(rest, &n[d..]));
        }
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some(b'#'), Some(c)) if c.is_ascii_digit() => go(&p[1..], &n[1..]),
            (Some(b'#'), _) => false,
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && go(&p[1..], &n[1..]),
            _ => false,
        }
    }
    go(pattern.as_bytes(), name.as_bytes())
}

impl Folder {
    pub fn kind(&self, name: &str) -> Kind {
        let any = |l: &[String]| l.iter().any(|p| fits(p, name));
        if any(&self.settings) {
            Kind::Settings
        } else if any(&self.loaded) {
            Kind::Loaded
        } else if any(&self.files) {
            Kind::Plain
        } else {
            Kind::Unknown
        }
    }
}

impl Definition {
    /// Everything a mistake here could reach is checked, because the setup deletes by this list.
    pub fn check(&self) -> Result<(), String> {
        let ensure = |ok: bool, what: &str| ok.then_some(()).ok_or_else(|| what.to_string());
        let id = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
        ensure((3..=40).contains(&self.id.len()) && self.id.bytes().all(id), "id: a-z, 0-9 and - only")?;
        // `state` lies beside the folders with the ids.
        ensure(self.id.starts_with("karasu"), "id: has to start with karasu")?;
        ensure(safe_name(&self.name) && self.name.len() <= 50, "name: not a safe folder name")?;
        ensure(!self.name.eq_ignore_ascii_case("setup"), "name: Setup is the folder of the setups")?;
        let line = |s: &str| !s.is_empty() && s.len() <= 80 && !s.chars().any(char::is_control);
        ensure(line(&self.publisher), "publisher")?;
        ensure(crate::version::valid(&self.version), "version: like 1.2.3 or 1.2.3-trial")?;
        ensure(safe_name(&self.exe) && self.exe.to_ascii_lowercase().ends_with(".exe"), "exe")?;
        if let Some(w) = &self.website {
            ensure(line(w) && w.starts_with("https://"), "website: https only")?;
        }
        // A name of our own at the top, so no list can ever point into a folder of others.
        let ours = |p: &str| {
            let top = p.split('/').next().unwrap_or_default().to_ascii_lowercase();
            safe_path(p) && top.starts_with("karasu") && top != "karasu"
        };
        for (list, what) in [(&self.data, "data"), (&self.old_program, "old-program")] {
            for (i, f) in list.iter().enumerate() {
                let same = |p: &str| {
                    list[..i].iter().any(|o| o.folder.eq_ignore_ascii_case(p))
                };
                ensure(ours(&f.folder), &format!("{what}: {} is not a Karasu folder", f.folder))?;
                ensure(!same(&f.folder), &format!("{what}: {} is there twice", f.folder))?;
                if let Some((parent, _)) = f.folder.rsplit_once('/') {
                    ensure(list[..i].iter().any(|o| o.folder == parent), &format!("{what}: {parent} has to come before {}", f.folder))?;
                }
                for p in f.files.iter().chain(&f.settings).chain(&f.loaded) {
                    ensure(pattern_ok(p), &format!("{what}: {p} is not a safe name"))?;
                }
            }
        }
        for m in &self.old_mutex {
            let ours = m.strip_prefix(r"Global\")
                .is_some_and(|n| safe_name(n) && n.to_ascii_lowercase().starts_with("karasu"));
            ensure(ours, &format!(r"old-mutex: {m} is not like Global\Karasu…"))?;
        }
        if let Some(lock) = &self.lock {
            let known = lock.rsplit_once('/').is_some_and(|(dir, name)| {
                self.data.iter().any(|f| f.folder == dir && f.kind(name) == Kind::Plain)
            });
            ensure(known, "lock: has to be one of the files of a data folder")?;
        }
        if let Some(a) = &self.autostart {
            ensure(safe_name(&a.task) && a.task.to_ascii_lowercase().starts_with("karasu"), "autostart: task")?;
            let plain = |b: u8| b.is_ascii_alphanumeric() || b" -_=.".contains(&b);
            ensure(a.arguments.len() <= 200 && a.arguments.bytes().all(plain), "autostart: arguments")?;
            if let Some(old) = &a.old_exe {
                let known = old.rsplit_once('/').is_some_and(|(dir, name)| {
                    self.old_program.iter().any(|f| f.folder == dir && f.kind(name) == Kind::Plain)
                });
                ensure(known, "autostart: old-exe has to be a file of an old-program folder")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample() -> Definition {
        let folder = |folder: &str, files: &[&str], settings: &[&str], loaded: &[&str]| Folder {
            folder: folder.into(),
            files: files.iter().map(|s| s.to_string()).collect(),
            settings: settings.iter().map(|s| s.to_string()).collect(),
            loaded: loaded.iter().map(|s| s.to_string()).collect(),
        };
        Definition {
            id: "karasu-test".into(),
            name: "Karasu Test".into(),
            publisher: "Karasu".into(),
            version: "1.0.0".into(),
            exe: "karasu-test.exe".into(),
            website: None,
            lock: Some("KarasuTest/instance/app.lock".into()),
            open_when_done: false,
            old_mutex: vec![],
            data: vec![
                folder("KarasuTest", &["cache.toml"], &["config.toml"], &[]),
                folder("KarasuTest/bin", &[], &[], &["driver.sys", "driver.sys.old-{n}"]),
                folder("KarasuTest/logs", &["app.log.####-##-##"], &[], &[]),
                folder("KarasuTest/instance", &["app.lock", "show-{n}"], &[], &[]),
            ],
            old_program: vec![folder("KarasuTest", &["karasu-test.exe"], &[], &[])],
            autostart: Some(Autostart {
                task: "Karasu Test".into(),
                arguments: "--autostart".into(),
                old_exe: Some("KarasuTest/karasu-test.exe".into()),
            }),
        }
    }

    #[test]
    fn patterns() {
        for (p, n, want) in [
            ("app.log.####-##-##", "APP.log.2026-12-23", true),
            ("app.log.####-##-##", "app.log.2026-1-23", false),
            ("a.old-{n}", "a.old-", false),
            ("a.old-{n}", "a.old-77", true),
            ("a.{n}.tmp", "a.123.tmp", true),
            ("a.{n}.tmp", "a.12x.tmp", false),
            ("config.toml", "config.toml.bak", false),
            ("{n}{n}", "1", false),
            ("a", "", false),
        ] {
            assert_eq!(fits(p, n), want, "{p} {n}");
        }
    }

    #[test]
    fn dangerous_definitions_are_refused() {
        sample().check().unwrap();
        let bad: [fn(&mut Definition); 19] = [
            |d| d.id = "..".into(),
            |d| d.id = "state".into(),
            |d| d.name = r"..\Windows".into(),
            |d| d.name = "Setup".into(),
            |d| d.name = "Karasu.".into(),
            |d| d.version = "1".into(),
            |d| d.exe = "a/b.exe".into(),
            |d| d.data[0].folder = "Microsoft".into(),
            |d| d.data[0].folder = "Karasu/../Microsoft".into(),
            |d| d.data[1].folder = r"KarasuTest\bin".into(),
            |d| d.data[1].folder = "KarasuOther/bin".into(),
            |d| d.data[0].files.push("*".into()),
            |d| d.data[0].files.push("../x".into()),
            |d| d.data[0].files.push("C:".into()),
            |d| d.data[0].files.push("nul.txt".into()),
            |d| d.old_program[0].folder = "Karasu".into(),
            |d| d.lock = Some("KarasuTest/other.lock".into()),
            |d| d.autostart.as_mut().unwrap().old_exe = Some("Windows/explorer.exe".into()),
            |d| d.autostart.as_mut().unwrap().arguments = "</Arguments>".into(),
        ];
        for (i, change) in bad.iter().enumerate() {
            let mut d = sample();
            change(&mut d);
            assert!(d.check().is_err(), "{i}");
        }
    }

    #[test]
    fn a_mutex_of_an_earlier_version_is_one_of_ours() {
        let with = |name: &str| Definition { old_mutex: vec![name.into()], ..sample() }.check();
        assert_eq!(with(r"Global\KarasuDPI"), Ok(()));
        for bad in ["", "KarasuDPI", r"Global\", r"Global\Other", r"Local\KarasuDPI", r"global\KarasuDPI", r"Global\Karasu\x"] {
            assert!(with(bad).is_err(), "{bad}");
        }
    }
}
