//! What the setup says.

use karasu_setup_core::{Note, Stop};

/// A title and an explanation.
pub fn stop(s: &Stop, app: &str) -> (String, String) {
    let t = |a: &str, b: String| (a.to_string(), b);
    match s {
        Stop::AppOpen => t("The app is open", format!("Close {app} and try again.")),
        Stop::Busy => t("Another setup is running", "Wait until it is done and try again.".into()),
        Stop::Newer { installed } => t(
            "A newer version is installed",
            format!("Version {installed} stays. To go back, remove it first and keep your settings."),
        ),
        Stop::NotInstalled => t("Nothing to do", format!("{app} is not installed.")),
        Stop::Damaged(what) => t(
            "This setup file is damaged",
            format!("Nothing was changed. Download it again. ({what})"),
        ),
        Stop::Link(p) => t(
            "Stopped to be safe",
            format!("Nothing was changed. A link is in the place of a folder or file of the app: {}", p.display()),
        ),
        Stop::Untrusted(p) => t(
            "Stopped to be safe",
            format!("Nothing was changed. Other programs could have written to this folder: {}", p.display()),
        ),
        Stop::Failed { what, why } => t(
            "It did not work",
            format!("Everything is as it was before. Could not {what}: {why}"),
        ),
        Stop::Unfinished { what, why } => t(
            "Not finished",
            format!("Start this setup again to finish. Could not {what}: {why}"),
        ),
    }
}

pub fn note(n: &Note) -> String {
    match n {
        Note::Unknown(p) => format!("Not ours, left alone: {}", p.display()),
        Note::AtRestart(p) => format!("Deleted when Windows restarts: {}", p.display()),
        Note::InUse(p) => format!("Still in use: {}", p.display()),
        Note::Foreign(p) => format!("Left alone, because other programs could have made it: {}", p.display()),
        Note::Stays(p) => format!("Could not be deleted: {}", p.display()),
        Note::StartsOld => "Start with Windows still opens the old version. Switch it off and on in the app.".into(),
        Note::TaskUnread(task) => format!("The task \"{task}\" in Windows' Task Scheduler could not be read and was left alone. Delete it there if you made it with the app."),
        Note::StartLost => "Start with Windows is off now. Switch it on again in the app.".into(),
    }
}
