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

/// The user the task runs as, as a SID.
fn user(xml: &str) -> Option<&str> {
    let (_, principals) = xml.split_once("<Principals>")?;
    let (_, rest) = principals.split_once("<UserId>")?;
    let (sid, _) = rest.split_once("</UserId>")?;
    let good = sid.len() < 190
        && sid.strip_prefix("S-1-").is_some_and(|r| {
            r.split('-').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
    good.then_some(sid)
}

/// The same task Karasu DPI makes: elevated, at logon, also on battery and without a time limit.
/// Only administrators may change it.
pub fn task_xml(d: &Definition, exe: &Path, sid: &str) -> String {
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
    let sid = if starts(&found, &old) {
        let Some(sid) = found.as_deref().and_then(user).map(String::from) else {
            return give_up(Note::StartsOld);
        };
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
            .create_task(&a.task, &task_xml(&d, exe, &sid), work)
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
/// is not known to be gone.
pub(crate) fn remove(job: &Job, d: &Definition) -> std::io::Result<()> {
    let Some(a) = &d.autostart else { return Ok(()) };
    let mut ours: Vec<PathBuf> = vec![job.places.app(d).join(&d.exe)];
    ours.extend(a.old_exe.as_ref().map(|p| job.places.program(p)));
    let there = || {
        let xml = job.system.task(&a.task)?;
        std::io::Result::Ok(xml.is_some_and(|x| ours.iter().any(|exe| x.contains(&command(exe)))))
    };
    if there()? {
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
    fn the_user_is_taken_only_as_a_sid() {
        let d = crate::definition::tests::sample();
        let xml = |sid: &str| task_xml(&d, Path::new(r"C:\A & B\x.exe"), sid);
        assert_eq!(user(&xml("S-1-5-21-1-2-3-1001")), Some("S-1-5-21-1-2-3-1001"));
        for bad in ["", "PC\\user", "S-1-", "S-1-5-", "S-1-5</UserId><x>", "S-1-5-2a"] {
            assert_ne!(user(&xml(bad)).unwrap_or(""), bad.to_string() + " ", "{bad}");
            assert!(user(&xml(bad)).is_none_or(|s| s == "S-1-5"), "{bad}");
        }
        assert!(xml("S-1-5-18").contains(r"<Command>C:\A &amp; B\x.exe</Command>"));
    }
}
