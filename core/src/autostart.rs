//! The task behind the app's "Start with Windows". The app makes it; the setup turns the one of
//! an earlier version, which starts a copy in another folder, towards the installed app.

use crate::definition::Definition;
use crate::journal::Journal;
use crate::{Job, Note};
use std::path::{Path, PathBuf};

fn command(exe: &Path) -> String {
    format!("<Command>{}</Command>", escape(&exe.display().to_string()))
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// What is in the element `name`. `None` when there is none or more than one.
fn only<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let start = format!("<{name}");
    let mut found = xml
        .match_indices(&start)
        .filter(|(i, _)| xml[i + start.len()..].starts_with(['>', ' ', '\t', '\r', '\n']));
    let (at, _) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let (_, rest) = xml[at..].split_once('>')?;
    Some(rest.split_once(&format!("</{name}>"))?.0.trim())
}

/// The user of a task that does nothing but start `exe`, elevated, and whether it is switched on.
/// Anybody can make a task with our name; one that is not wholly as the app makes it is not
/// taken over.
fn ours<'a>(xml: &'a str, exe: &Path) -> Option<(&'a str, bool)> {
    // A comment could hide what counts.
    if xml.contains("<!") {
        return None;
    }
    let actions = only(xml, "Actions")?;
    let exec = only(actions, "Exec")?;
    let alone = actions.starts_with("<Exec") && actions.ends_with("</Exec>");
    if !alone || only(exec, "Command")? != escape(&exe.display().to_string()) {
        return None;
    }
    let principal = only(only(xml, "Principals")?, "Principal")?;
    // Only an administrator can make such a task.
    if only(principal, "RunLevel")? != "HighestAvailable" {
        return None;
    }
    // The task has a switch, and its trigger another.
    Some((user(principal)?, !xml.contains("<Enabled>false</Enabled>")))
}

/// The user in a `Principal`, as a SID.
fn user(principal: &str) -> Option<&str> {
    let sid = only(principal, "UserId")?;
    let good = sid.len() < 190
        && sid.strip_prefix("S-1-").is_some_and(|r| {
            r.split('-').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
    good.then_some(sid)
}

/// The same task Karasu DPI makes: elevated, at logon, also on battery and without a time limit.
/// Only administrators may change it.
pub fn task_xml(d: &Definition, exe: &Path, sid: &str) -> String {
    task(d, exe, sid, true)
}

fn task(d: &Definition, exe: &Path, sid: &str, enabled: bool) -> String {
    let arguments = d.autostart.as_ref().map_or("", |a| &a.arguments);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <SecurityDescriptor>O:BAD:P(A;;FA;;;BA)(A;;FA;;;SY)</SecurityDescriptor>
    <Description>Starts {name} in the tray. Made by the app's "Start with Windows" switch.</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{sid}</UserId>
    </LogonTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <UserId>{sid}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <Enabled>{enabled}</Enabled>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      {command}
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        name = escape(&d.name),
        command = command(exe),
    )
}

/// Turn the task of an earlier version towards the installed app. True when no task needs the
/// earlier version any more. Between deleting and making it again the journal knows the user.
pub(crate) fn migrate(job: &Job, j: &mut Journal, work: &Path, notes: &mut Vec<Note>) -> bool {
    let d = j.new.definition.clone();
    let Some(a) = &d.autostart else { return true };
    let Some(old) = a.old_exe.as_ref().map(|p| job.places.program(p)) else { return true };
    let new = job.places.app(&d).join(&d.exe);
    let before = j.start.clone();
    let mut remember = |sid: Option<String>| {
        j.start = sid;
        j.save(work).is_ok()
    };
    let starts = |xml: &Option<String>, exe: &Path| xml.as_ref().is_some_and(|x| x.contains(&command(exe)));
    let mut give_up = |note: Note| {
        notes.push(note);
        false
    };
    // Not knowing is not the same as "there is none".
    let Ok(found) = job.system.task(&a.task) else {
        // The journal stays while a task is still to be made.
        return give_up(if before.is_some() { Note::StartLost } else { Note::StartsOld });
    };
    // The journal knows only the user: after a cut in between, the task is switched on.
    let mut enabled = true;
    let sid = if starts(&found, &old) {
        let Some((sid, on)) = found.as_deref().and_then(|x| ours(x, &old)) else {
            return give_up(Note::StartsOld);
        };
        let sid = sid.to_string();
        enabled = on;
        // Deleted and made anew: a change would leave the old rights.
        let gone = remember(Some(sid.clone()))
            && job.step("delete the old task").is_ok()
            && job.system.delete_task(&a.task).is_ok();
        if !gone {
            remember(None);
            return give_up(Note::StartsOld);
        }
        sid
    } else {
        // Cut off in the middle the last time.
        match before.clone().filter(|_| found.is_none()) {
            Some(sid) => sid,
            None => {
                if before.is_some() {
                    remember(None);
                }
                return true;
            }
        }
    };
    let make = |exe: &Path| {
        let made = job
            .system
            .create_task(&a.task, &task(&d, exe, &sid, enabled), work)
            .is_ok();
        made && job.system.task(&a.task).is_ok_and(|x| starts(&x, exe))
    };
    let turned = job.step("make the new task").is_ok() && make(&new);
    if turned {
        remember(None);
        return true;
    }
    let _ = job.system.delete_task(&a.task);
    let kept = make(&old);
    remember(None);
    give_up(if kept { Note::StartsOld } else { Note::StartLost })
}

/// Before a removal: delete the task if it starts this app, whichever version. An error when it
/// is ours and not known to be gone. One that cannot be read is told and left: every user can put
/// a file with its name among the tasks, and that must not keep the app here for ever.
pub(crate) fn remove(job: &Job, d: &Definition, notes: &mut Vec<Note>) -> std::io::Result<()> {
    let Some(a) = &d.autostart else { return Ok(()) };
    let mut ours: Vec<PathBuf> = vec![job.places.app(d).join(&d.exe)];
    ours.extend(a.old_exe.as_ref().map(|p| job.places.program(p)));
    let there = || {
        let xml = job.system.task(&a.task)?;
        std::io::Result::Ok(xml.is_some_and(|x| ours.iter().any(|exe| x.contains(&command(exe)))))
    };
    // Windows may have been busy; what cannot be read for good fails each time.
    let mut answer = there();
    for _ in 0..2 {
        if answer.is_err() {
            std::thread::sleep(job.places.patience);
            answer = there();
        }
    }
    let Ok(ours) = answer else {
        notes.push(Note::TaskUnread(a.task.clone()));
        return Ok(());
    };
    if ours {
        job.system.delete_task(&a.task)?;
        if there()? {
            return Err(std::io::Error::other("the task is still there"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_task_as_the_app_makes_it_is_ours() {
        let d = crate::definition::tests::sample();
        let exe = Path::new(r"C:\A & B\x.exe");
        let good = task_xml(&d, exe, "S-1-5-21-1-2-3-1001");
        assert_eq!(ours(&good, exe), Some(("S-1-5-21-1-2-3-1001", true)));
        let off = task(&d, exe, "S-1-5-21-1-2-3-1001", false);
        assert_eq!(ours(&off, exe), Some(("S-1-5-21-1-2-3-1001", false)));
        let trigger = good.replacen("<LogonTrigger>\n      <Enabled>true", "<LogonTrigger>\n      <Enabled>false", 1);
        assert_ne!(trigger, good);
        assert_eq!(ours(&trigger, exe), Some(("S-1-5-21-1-2-3-1001", false)));
        // 26.12.2 wrote no switch for the task.
        let without = good.replacen("    <Enabled>true</Enabled>\n    <Mult", "    <Mult", 1);
        assert_ne!(without, good);
        assert_eq!(ours(&without, exe), Some(("S-1-5-21-1-2-3-1001", true)));
        assert_eq!(ours(&good, Path::new(r"C:\other.exe")), None);
        let principal = "<Principal id=\"x\"><UserId>S-1-5-18</UserId></Principal><Principal id=";
        for (from, to) in [
            ("<Exec>", "<Exec><Command>evil.exe</Command></Exec><Exec>"),
            ("</Exec>", "</Exec><ComHandler><ClassId>x</ClassId></ComHandler>"),
            ("<RunLevel>HighestAvailable", "<RunLevel>LeastPrivilege"),
            ("<Principal id=", principal),
            ("<Actions ", "<!-- --><Actions "),
        ] {
            let changed = good.replacen(from, to, 1);
            assert_ne!(changed, good, "{from}");
            assert_eq!(ours(&changed, exe), None, "{to}");
        }
    }

    #[test]
    fn the_user_is_taken_only_as_a_sid() {
        let d = crate::definition::tests::sample();
        let exe = Path::new(r"C:\A & B\x.exe");
        let xml = |sid: &str| task_xml(&d, exe, sid);
        for bad in ["", "PC\\user", "S-1-", "S-1-5-", "S-1-5</UserId><x>", "S-1-5-2a"] {
            assert!(ours(&xml(bad), exe).is_none_or(|(s, _)| s == "S-1-5"), "{bad}");
        }
        assert!(xml("S-1-5-18").contains(r"<Command>C:\A &amp; B\x.exe</Command>"));
    }
}
