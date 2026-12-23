//! A harmless app: one window and one setting. It works only inside the folder of a trial and
//! writes nothing anywhere else.

#![windows_subsystem = "windows"]

use std::fs::{self, File};
use std::path::PathBuf;

slint::include_modules!();

/// `<trial>\ProgramData\KarasuSample`, when this runs from `<trial>\Program Files\Karasu\…`.
fn data() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let above: Vec<_> = exe.ancestors().collect();
    let named = |i: usize, n: &str| above.get(i).and_then(|p| p.file_name()).is_some_and(|f| f == n);
    let root = above.get(4)?;
    let trial = named(2, "Karasu") && named(3, "Program Files") && root.join("Windows").is_dir()
        && root.parent().is_some();
    trial.then(|| root.join("ProgramData").join("KarasuSample"))
}

fn main() -> Result<(), slint::PlatformError> {
    let w = Sample::new()?;
    w.set_version(env!("SAMPLE_VERSION").into());
    let Some(data) = data() else {
        w.set_problem("This app only runs inside the folder of a trial.".into());
        return w.run();
    };
    let made = fs::create_dir_all(data.join("instance"))
        .and_then(|()| File::options().read(true).write(true).create(true).truncate(false).open(data.join("instance").join("app.lock")));
    let lock = match made {
        Ok(f) => f,
        Err(e) => {
            w.set_problem(e.to_string().into());
            return w.run();
        }
    };
    if lock.try_lock().is_err() {
        // Open already, or the setup is at work.
        return Ok(());
    }
    let _ = fs::write(data.join("cache.txt"), env!("SAMPLE_VERSION"));
    let setting = data.join("setting.txt");
    w.set_note(fs::read_to_string(&setting).unwrap_or_default().into());
    w.on_edited(move |t| {
        let _ = fs::write(&setting, t.as_str());
    });
    w.run()
}
