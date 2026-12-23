//! Open the app when the user asks for it on the finished page: the one program of the app the
//! setup ever starts, and only for a definition that says `open-when-done`.
//!
//! It gets the administrator rights of the setup, so it has to be exactly the file that was
//! installed: at its fixed place below folders we trust, with the hash of the installed list, and
//! held from the check until the process exists so that nothing can take its place in between.

use crate::install::installed;
use crate::package::sha256;
use crate::places::{join, system_dir};
use crate::secure::wide;
use crate::{failed, files, on, Job, Result, Stop};
use std::ffi::c_void;
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::Security::{TOKEN_DUPLICATE, TOKEN_QUERY};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ,
};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, GetCurrentProcess, OpenProcessToken, CREATE_UNICODE_ENVIRONMENT,
    PROCESS_INFORMATION, STARTUPINFOW,
};

/// Start the installed app with this id and return the number of its process. The setup must not
/// hold the lock of the app any more.
pub fn open(job: &Job, id: &str) -> Result<u32> {
    let missing = || Stop::NotInstalled;
    let list = installed(job, id)?.ok_or_else(missing)?;
    let d = &list.definition;
    let app = job.places.app(d);
    // Both stay in their place, and are what they should be, until the process exists.
    let _base = files::hold(&job.places.base(), &job.places.rules, false)?.ok_or_else(missing)?;
    let _app = files::hold(&app, &job.places.rules, false)?.ok_or_else(missing)?;
    let path = join(&app, &d.exe);
    // Nobody else may write to it, rename it or delete it while this is open.
    let mut file = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)
        .map_err(on(&path, "open"))?;
    let attributes = file.metadata().map_err(on(&path, "look at"))?.file_attributes();
    if attributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0 {
        return Err(Stop::Link(path));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(on(&path, "read"))?;
    let hash = sha256(&bytes);
    if !list.files.iter().any(|f| f.path == d.exe && f.sha256 == hash) {
        return Err(failed(format!("open {}", path.display()), "it is not the file that was installed"));
    }
    job.step("open the app")?;
    start(&path).map_err(on(&path, "start"))
}

/// The variables a normal elevated start would give the app. Windows builds them anew for the user
/// of our token; none is taken over from this process, whose own are cleaned.
struct Variables(*mut c_void);

impl Variables {
    fn of_our_user() -> io::Result<Variables> {
        let mut token = null_mut();
        // SAFETY: our own process and a valid out pointer.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut block = null_mut();
        // SAFETY: a valid out pointer and a live token; 0 takes nothing from this process. The
        // token is closed once.
        unsafe {
            let ok = CreateEnvironmentBlock(&mut block, token, 0);
            // Read before anything else can change it.
            let made = if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(Variables(block)) };
            CloseHandle(token);
            made
        }
    }
}

impl Drop for Variables {
    fn drop(&mut self) {
        // SAFETY: made by CreateEnvironmentBlock and destroyed once.
        unsafe { DestroyEnvironmentBlock(self.0) };
    }
}

/// No shell, no search for the program, no arguments, no handle of ours, and nothing from the
/// variables or the current folder of whoever started the setup.
fn start(exe: &Path) -> io::Result<u32> {
    let name = wide(exe);
    // What the program sees as its own name. In quotes: a path with a space is one word.
    let mut line: Vec<u16> =
        "\"".encode_utf16().chain(name[..name.len() - 1].iter().copied()).chain("\"\0".encode_utf16()).collect();
    // Without them there is no start: the app would not be what the user knows.
    let variables = Variables::of_our_user()?;
    let folder = wide(system_dir());
    // SAFETY: plain structures, for which all zero is a valid value.
    let (mut startup, mut made): (STARTUPINFOW, PROCESS_INFORMATION) = unsafe { std::mem::zeroed() };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    // SAFETY: NUL-terminated texts, the command line in a buffer that may be written to, a live
    // block of variables in Unicode, and valid structures.
    let ok = unsafe {
        CreateProcessW(
            name.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            CREATE_UNICODE_ENVIRONMENT,
            variables.0,
            folder.as_ptr(),
            &startup,
            &mut made,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both were just given to us and are closed once.
    unsafe {
        CloseHandle(made.hThread);
        CloseHandle(made.hProcess);
    }
    Ok(made.dwProcessId)
}
