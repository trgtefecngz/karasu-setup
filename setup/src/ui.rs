//! The window: one page after the other, with the work in a thread of its own.

use crate::run::{code, Code, Offer, Setup as App, Task};
use crate::words;
use karasu_setup_core::{Outcome, Stop};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

slint::include_modules!();

type Fact = (SharedString, SharedString);

/// What the two buttons do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Do {
    Nothing,
    Close,
    Run(Task),
    AskRemove,
    /// Open the app and close the setup.
    Open,
    /// Back to the first page.
    Start,
    /// Stop waiting for the app to be closed.
    StopWaiting,
}

struct State {
    first: Cell<Do>,
    second: Cell<Do>,
    code: Cell<Code>,
    /// Only the question whether to remove was wanted, from Windows' list of apps.
    remove_only: bool,
    waiting: Arc<AtomicBool>,
}

fn list<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

/// Everything a page shows.
struct View<'a> {
    page: Page,
    heading: String,
    text: String,
    tone: Tone,
    first: (&'a str, Do),
    second: (&'a str, Do),
}

fn put(w: &Setup, s: &State, v: View) {
    w.set_heading(v.heading.into());
    w.set_text(v.text.into());
    w.set_tone(v.tone);
    w.set_primary(v.first.0.into());
    w.set_primary_danger(matches!(v.first.1, Do::Run(Task::Remove { .. })));
    w.set_secondary(v.second.0.into());
    s.first.set(v.first.1);
    s.second.set(v.second.1);
    w.set_page(v.page);
    w.invoke_focus_page();
}

fn start(w: &Setup, s: &State, app: &App) {
    let d = &app.manifest.definition;
    let offer = match app.offer() {
        Ok(o) => o,
        Err(stop) => return result(w, s, (&d.name, &d.version), Task::Install, &Err(stop), false),
    };
    let name = &d.name;
    let (heading, text, first, second) = match &offer {
        Offer::Install => (
            format!("Install {name}"),
            "For everyone who uses this PC.".to_string(),
            ("Install", Do::Run(Task::Install)),
            ("Cancel", Do::Close),
        ),
        Offer::Update { from } => (
            format!("Update {name}"),
            format!("Version {from} is installed. Your settings stay."),
            ("Update", Do::Run(Task::Install)),
            ("Remove", Do::AskRemove),
        ),
        Offer::Repair => (
            format!("{name} is installed"),
            "Repair writes the program files again. Your settings stay.".to_string(),
            ("Repair", Do::Run(Task::Repair)),
            ("Remove", Do::AskRemove),
        ),
        Offer::Newer { installed } => {
            let (heading, text) = words::stop(&Stop::Newer { installed: installed.clone() }, name);
            (heading, text, ("Close", Do::Close), ("Remove", Do::AskRemove))
        }
    };
    let facts: Vec<Fact> = vec![
        ("Version".into(), d.version.as_str().into()),
        ("Publisher".into(), d.publisher.as_str().into()),
        ("Folder".into(), app.places.app(d).display().to_string().into()),
    ];
    w.set_facts(list(facts));
    put(w, s, View { page: Page::Start, heading, text, tone: Tone::Off, first, second });
}

fn ask_remove(w: &Setup, s: &State, app: &App) {
    w.set_keep(true);
    w.set_has_settings(app.has_settings());
    put(w, s, View {
        page: Page::Confirm,
        heading: format!("Remove {}?", app.manifest.definition.name),
        text: "This deletes the app and what it wrote, for everyone who uses this PC.".into(),
        tone: Tone::Off,
        first: ("Remove", Do::Run(Task::Remove { keep: true })),
        second: ("Cancel", if s.remove_only { Do::Close } else { Do::Start }),
    });
}

fn working(w: &Setup, s: &State, name: &str, task: Task) {
    let word = match task {
        Task::Install => "Installing",
        Task::Repair => "Repairing",
        Task::Remove { .. } => "Removing",
    };
    put(w, s, View {
        page: Page::Working,
        heading: format!("{word} {name}…"),
        text: String::new(),
        tone: Tone::Busy,
        first: ("", Do::Nothing),
        second: ("", Do::Nothing),
    });
}

fn close_first(w: &Setup, s: &State, name: &str) {
    put(w, s, View {
        page: Page::Open,
        heading: format!("Close {name} to continue"),
        text: format!(
            "Right-click the {name} icon next to the clock and choose Quit. If you do not see the icon, \
             click ^ there first.\nSetup then goes on by itself."
        ),
        tone: Tone::Warning,
        first: ("", Do::Nothing),
        second: ("Cancel", Do::StopWaiting),
    });
}

/// `offer`: the button that opens the app is there.
fn result(w: &Setup, s: &State, (name, version): (&str, &str), task: Task, done: &Result<Outcome, Stop>, offer: bool) {
    let code = code(done.as_ref());
    s.code.set(code);
    let notes = done.as_ref().map_or_else(|_| vec![], |o| o.notes.iter().map(|n| words::note(n).into()).collect());
    let again = Do::Run(task);
    let (tone, heading, text, first, second) = match (done, task) {
        (Err(stop), _) => {
            let (heading, text) = words::stop(stop, name);
            let retry = !matches!(stop, Stop::Damaged(_) | Stop::Newer { .. } | Stop::NotInstalled);
            let tone = if matches!(stop, Stop::NotInstalled) { Tone::Off } else { Tone::Error };
            if retry {
                (tone, heading, text, ("Try again", again), ("Close", Do::Close))
            } else {
                (tone, heading, text, ("Close", Do::Close), ("", Do::Nothing))
            }
        }
        (Ok(o), Task::Remove { .. }) if o.partial => (
            Tone::Warning,
            "Some things could not be removed".to_string(),
            "Close programs that may use them, then try again. The app stays in Windows' list until then.".to_string(),
            ("Try again", again),
            ("Close", Do::Close),
        ),
        (Ok(o), Task::Remove { .. }) => {
            let mut text = String::new();
            if o.kept {
                text.push_str("Your settings were kept. ");
            }
            text.push_str(if o.restart {
                "Choose Restart in Windows to delete the last files. Shut down may not be enough."
            } else {
                "You can now delete the setup file you downloaded."
            });
            let tone = if o.restart { Tone::Warning } else { Tone::Good };
            (tone, format!("{name} was removed"), text, ("Close", Do::Close), ("", Do::Nothing))
        }
        (Ok(_), Task::Repair | Task::Install) => (
            Tone::Good,
            match task {
                Task::Repair => format!("{name} was repaired"),
                _ => format!("{name} {version} is installed"),
            },
            "Open it from the Start menu.".into(),
            ("Close", Do::Close),
            ("", Do::Nothing),
        ),
    };
    let button = format!("Open {name}");
    let (text, first, second) = if offer {
        ("You can also open it later from the Start menu.".into(), (button.as_str(), Do::Open), first)
    } else {
        (text, first, second)
    };
    w.set_notes(list(notes));
    put(w, s, View { page: Page::Result, heading, text, tone, first, second });
}

/// The app could not be opened: the finished page stays, with one sentence about that.
fn not_opened(w: &Setup, s: &State, name: &str) {
    w.set_text(format!("{name} could not be opened from here, so open it from the Start menu.").into());
    w.set_primary("Close".into());
    w.set_secondary("".into());
    s.first.set(Do::Close);
    s.second.set(Do::Nothing);
    w.invoke_focus_page();
}

fn window(name: &str) -> Option<Setup> {
    let w = Setup::new().ok()?;
    w.set_app(name.into());
    w.set_trial(cfg!(feature = "trial"));
    Some(w)
}

fn state(remove_only: bool) -> Rc<State> {
    Rc::new(State {
        first: Cell::new(Do::Nothing),
        second: Cell::new(Do::Nothing),
        code: Cell::new(Code::Cancelled),
        remove_only,
        waiting: Arc::default(),
    })
}

/// The setup itself cannot be used.
pub fn broken(stop: &Stop) -> Code {
    let Some(w) = window("Karasu") else { return Code::Failed };
    let s = state(false);
    result(&w, &s, ("The app", ""), Task::Install, &Err(stop.clone()), false);
    w.set_primary("Close".into());
    w.set_secondary("".into());
    w.on_first(|| {
        let _ = slint::quit_event_loop();
    });
    let _ = w.run();
    s.code.get()
}

thread_local! {
    /// The state of the window, for what a worker sends back to this thread.
    static STATE: Cell<Option<Rc<State>>> = const { Cell::new(None) };
}

fn with_state(f: impl FnOnce(&State)) {
    if let Some(s) = STATE.take() {
        f(&s);
        STATE.set(Some(s));
    }
}

fn work(w: &Setup, s: &State, app: &Arc<App>, task: Task) {
    let task = match task {
        Task::Remove { .. } => Task::Remove { keep: w.get_keep() },
        other => other,
    };
    let name = app.manifest.definition.name.clone();
    let version = app.manifest.definition.version.clone();
    working(w, s, &name, task);
    s.waiting.store(true, Ordering::Relaxed);
    let (weak, app, waiting) = (w.as_weak(), app.clone(), s.waiting.clone());
    std::thread::spawn(move || {
        let done = app.run_when_closed(task, &waiting, &|open| {
            let n = name.clone();
            let _ = weak.upgrade_in_event_loop(move |w| {
                with_state(|s| if open { close_first(&w, s, &n) } else { working(&w, s, &n, task) })
            });
        });
        let offer = app.offers_open(task, &done);
        let _ = weak.upgrade_in_event_loop(move |w| with_state(|s| result(&w, s, (&name, &version), task, &done, offer)));
    });
}

pub fn show(app: App, task: Option<Task>) -> Code {
    let app = Arc::new(app);
    let Some(w) = window(&app.manifest.definition.name) else { return Code::Failed };
    let s = state(matches!(task, Some(Task::Remove { .. })));
    STATE.set(Some(s.clone()));
    if s.remove_only { ask_remove(&w, &s, &app) } else { start(&w, &s, &app) }

    let press = {
        let (weak, s, app) = (w.as_weak(), s.clone(), app.clone());
        Rc::new(move |what: Do| {
            let Some(w) = weak.upgrade() else { return };
            match what {
                Do::Nothing => {}
                Do::Close => {
                    let _ = slint::quit_event_loop();
                }
                Do::Run(task) => work(&w, &s, &app, task),
                Do::AskRemove => ask_remove(&w, &s, &app),
                Do::Start => start(&w, &s, &app),
                Do::Open => match app.open_app() {
                    Ok(()) => {
                        // A second click that waits its turn starts no second one.
                        s.first.set(Do::Nothing);
                        let _ = slint::quit_event_loop();
                    }
                    Err(_) => not_opened(&w, &s, &app.manifest.definition.name),
                },
                Do::StopWaiting => s.waiting.store(false, Ordering::Relaxed),
            }
        })
    };
    let (p, st) = (press.clone(), s.clone());
    w.on_first(move || p(st.first.get()));
    let (p, st) = (press, s.clone());
    w.on_second(move || p(st.second.get()));
    #[cfg(feature = "trial")]
    w.on_show_files(|| {
        if let Some(root) = crate::source::trial_root() {
            let explorer = karasu_setup_core::places::windows_dir().join("explorer.exe");
            let _ = std::process::Command::new(explorer).arg(root).spawn();
        }
    });
    // Not in the middle of the work; the page for it has no buttons either.
    let (weak, st) = (w.as_weak(), s.clone());
    w.window().on_close_requested(move || match weak.upgrade().map(|w| w.get_page()) {
        Some(Page::Working) => slint::CloseRequestResponse::KeepWindowShown,
        Some(Page::Open) => {
            st.waiting.store(false, Ordering::Relaxed);
            slint::CloseRequestResponse::KeepWindowShown
        }
        _ => slint::CloseRequestResponse::HideWindow,
    });
    if w.run().is_err() {
        return Code::Failed;
    }
    s.code.get()
}

/// Every page as a picture, dark and light.
#[cfg(feature = "trial")]
pub fn shots(folder: &std::path::Path) -> Code {
    use karasu_setup_core::Note;
    let Some(w) = window("Karasu Sample") else { return Code::Failed };
    let s = state(false);
    let name = "Karasu Sample";
    let long = |n: usize| std::path::PathBuf::from(format!(r"C:\ProgramData\KarasuSample\a rather long folder name\file {n}.txt"));
    let facts: Vec<Fact> = vec![
        ("Version".into(), "1.1.0".into()),
        ("Publisher".into(), "Karasu".into()),
        ("Folder".into(), r"C:\Program Files\Karasu\Karasu Sample".into()),
    ];
    w.set_facts(list(facts));
    let page = |heading: &str, text: &str, first: (&'static str, Do), second: (&'static str, Do)| View {
        page: Page::Start,
        heading: heading.into(),
        text: text.into(),
        tone: Tone::Off,
        first,
        second,
    };
    let remove = Task::Remove { keep: true };
    let notes = (0..6).map(|i| if i % 2 == 0 { Note::Unknown(long(i)) } else { Note::InUse(long(i)) }).collect::<Vec<_>>();
    type Draw<'a> = Box<dyn Fn() + 'a>;
    let pages: Vec<(&str, Draw)> = vec![
        ("install", Box::new(|| put(&w, &s, page("Install Karasu Sample", "For everyone who uses this PC.", ("Install", Do::Close), ("Cancel", Do::Close))))),
        ("update", Box::new(|| put(&w, &s, page("Update Karasu Sample", "Version 1.0.0 is installed. Your settings stay.", ("Update", Do::Close), ("Remove", Do::Close))))),
        ("remove", Box::new(|| {
            w.set_has_settings(true);
            put(&w, &s, View {
                page: Page::Confirm,
                heading: "Remove Karasu Sample?".into(),
                text: "This deletes the app and what it wrote, for everyone who uses this PC.".into(),
                tone: Tone::Off,
                first: ("Remove", Do::Run(remove)),
                second: ("Cancel", Do::Close),
            });
        })),
        ("working", Box::new(|| working(&w, &s, name, Task::Install))),
        ("open", Box::new(|| close_first(&w, &s, name))),
        ("installed", Box::new(|| result(&w, &s, (name, "1.1.0"), Task::Install, &Ok(Outcome::default()), false))),
        ("installed-open", Box::new(|| result(&w, &s, (name, "1.1.0"), Task::Install, &Ok(Outcome::default()), true))),
        ("not-opened", Box::new(|| {
            result(&w, &s, (name, "1.1.0"), Task::Install, &Ok(Outcome::default()), true);
            not_opened(&w, &s, name);
        })),
        ("removed", Box::new(|| result(&w, &s, (name, "1.1.0"), remove, &Ok(Outcome { kept: true, ..Outcome::default() }), false))),
        ("partial", Box::new(|| result(&w, &s, (name, "1.1.0"), remove, &Ok(Outcome { partial: true, notes: notes.clone(), ..Outcome::default() }), false))),
        ("failed", Box::new(|| result(&w, &s, (name, "1.1.0"), Task::Install, &Err(Stop::Failed { what: format!("move {}", long(1).display()), why: "Erişim engellendi. (os error 5)".into() }), false))),
        ("untrusted", Box::new(|| result(&w, &s, (name, "1.1.0"), remove, &Err(Stop::Untrusted(long(1))), false))),
    ];
    let _ = std::fs::create_dir_all(folder);
    let _ = w.show();
    for dark in [true, false] {
        w.global::<Kf>().set_dark(dark);
        for (file, draw) in &pages {
            draw();
            let Ok(p) = w.window().take_snapshot() else { return Code::Failed };
            let file = folder.join(format!("{file}-{}.bmp", if dark { "dark" } else { "light" }));
            if std::fs::write(file, bmp(p.width(), p.height(), p.as_bytes())).is_err() {
                return Code::Failed;
            }
        }
    }
    Code::Done
}

#[cfg(feature = "trial")]
fn bmp(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    let mut out = b"BM".to_vec();
    for n in [54 + w * h * 4, 0, 54, 40, w, (h as i32).wrapping_neg() as u32, 0x0020_0001, 0, w * h * 4, 0, 0, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    out.extend(rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], 255]));
    out
}
