//! The setup of one app. Started from a download it carries everything in itself; the copy it
//! leaves in `Program Files\Karasu\Setup` has its package beside it.
//!
//! `[--install | --repair | --uninstall [--delete-settings]] [--silent]`

#![windows_subsystem = "windows"]

mod run;
mod source;
mod ui;
mod words;

use run::{Code, Setup, Task};
use windows_sys::Win32::System::LibraryLoader::{SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32};

struct Args {
    task: Option<Task>,
    silent: bool,
    #[cfg(feature = "trial")]
    shots: Option<std::path::PathBuf>,
}

fn args(mut list: impl Iterator<Item = String>) -> Option<Args> {
    let mut a = Args {
        task: None,
        silent: false,
        #[cfg(feature = "trial")]
        shots: None,
    };
    let mut delete = false;
    while let Some(arg) = list.next() {
        let task = match arg.as_str() {
            "--install" => Task::Install,
            "--repair" => Task::Repair,
            "--uninstall" => Task::Remove { keep: true },
            "--silent" => {
                a.silent = true;
                continue;
            }
            "--delete-settings" => {
                delete = true;
                continue;
            }
            #[cfg(feature = "trial")]
            "--shots" => {
                a.shots = Some(list.next()?.into());
                continue;
            }
            _ => return None,
        };
        if a.task.replace(task).is_some() {
            return None;
        }
    }
    if delete {
        a.task = match a.task {
            Some(Task::Remove { .. }) => Some(Task::Remove { keep: false }),
            _ => return None,
        };
    }
    // Silent means that nobody can be asked what to do.
    (!a.silent || a.task.is_some()).then_some(a)
}

fn main() {
    // First of all: no DLL from the folder this was downloaded to. It runs elevated, and any
    // program can put a file there.
    // SAFETY: a plain call with a documented flag.
    if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
        std::process::exit(Code::Failed as i32);
    }
    // The user's programs can set these for us, and some of them end or steer the interface.
    let ours: Vec<_> = std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|n| {
            let n = n.to_string_lossy().to_ascii_uppercase();
            n.starts_with("SLINT_") || n.starts_with("WINIT_") || n.starts_with("RUST_")
        })
        .collect();
    for name in ours {
        std::env::remove_var(name);
    }
    // A folder in use as the current one cannot be deleted.
    let _ = std::env::set_current_dir(karasu_setup_core::places::system_dir());

    let Some(args) = args(std::env::args().skip(1)) else {
        std::process::exit(Code::Arguments as i32);
    };
    let code = match Setup::open() {
        Err(stop) if args.silent => run::tell(Err(&stop), "the app"),
        Err(stop) => ui::broken(&stop),
        #[cfg(feature = "trial")]
        Ok(_) if args.shots.is_some() => ui::shots(&args.shots.unwrap_or_default()),
        Ok(setup) if args.silent => {
            let done = setup.run(args.task.unwrap_or(Task::Install));
            run::tell(done.as_ref(), &setup.manifest.definition.name)
        }
        Ok(setup) => ui::show(setup, args.task),
    };
    std::process::exit(code as i32);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let parse = |s: &str| args(s.split_whitespace().map(String::from)).map(|a| (a.task, a.silent));
        assert_eq!(parse(""), Some((None, false)));
        assert_eq!(parse("--uninstall"), Some((Some(Task::Remove { keep: true }), false)));
        assert_eq!(parse("--uninstall --silent"), Some((Some(Task::Remove { keep: true }), true)));
        assert_eq!(
            parse("--delete-settings --uninstall --silent"),
            Some((Some(Task::Remove { keep: false }), true))
        );
        for bad in ["--silent", "--delete-settings", "--install --uninstall", "/S", "--install x", "--install --delete-settings"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
