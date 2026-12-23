//! The few things we do to files, each without following links.

use crate::places::join;
use crate::secure::{self, Look, Rules};
use crate::{failed, on, Result, Stop};
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, HANDLE};
use windows_sys::Win32::Storage::FileSystem::{
    FileDispositionInfo, FileDispositionInfoEx, SetFileInformationByHandle, DELETE,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_FLAG_DELETE,
    FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
    FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
    FILE_SHARE_READ, FILE_SHARE_WRITE,
};

const READ_CONTROL: u32 = 0x0002_0000;
const ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
const ITSELF: u32 = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;

fn open(path: &Path, access: u32, share: u32) -> io::Result<File> {
    File::options().access_mode(access).share_mode(share).custom_flags(ITSELF).open(path)
}

/// Look at whatever has this name.
#[cfg(test)]
pub(crate) fn peek(path: &Path) -> io::Result<File> {
    open(path, READ_CONTROL | FILE_READ_ATTRIBUTES, ALL)
}

pub(crate) fn missing(e: &io::Error) -> bool {
    // Also when a folder on the way is missing.
    e.kind() == io::ErrorKind::NotFound
}

/// Is anything there, a dangling link included? An error counts as yes.
pub(crate) fn there(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(e) if missing(&e))
}

/// A trusted folder nobody can move or replace while this is alive. `None` when it is not there.
/// With `FILE_LIST_DIRECTORY` on purpose: a handle that only asks for attributes holds nothing.
pub(crate) fn hold(path: &Path, rules: &Rules, delete: bool) -> Result<Option<File>> {
    let access = READ_CONTROL | FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY;
    let access = if delete { access | DELETE } else { access };
    let f = match open(path, access, FILE_SHARE_READ | FILE_SHARE_WRITE) {
        Ok(f) => f,
        Err(e) if missing(&e) => return Ok(None),
        // Whoever keeps even administrators out was not us.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Err(Stop::Untrusted(path.into())),
        Err(e) => return Err(on(path, "open")(e)),
    };
    match secure::folder(&f, rules).map_err(on(path, "look at"))? {
        Look::Trusted => Ok(Some(f)),
        Look::Link => Err(Stop::Link(path.into())),
        Look::Untrusted => Err(Stop::Untrusted(path.into())),
    }
}

/// The same, made first when it is not there.
pub(crate) fn make(path: &Path, sddl: &str, rules: &Rules) -> Result<File> {
    secure::create(path, sddl).map_err(on(path, "create"))?;
    hold(path, rules, false)?.ok_or_else(|| failed(format!("create {}", path.display()), "it vanished"))
}

/// Delete what this handle stands for.
pub(crate) fn delete_open(file: &File) -> io::Result<()> {
    let handle = file.as_raw_handle() as HANDLE;
    // The name goes at once, also while somebody still has the file open.
    let now = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    let later = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: a live handle, and structures of the size and kind each call is told.
    unsafe {
        if SetFileInformationByHandle(handle, FileDispositionInfoEx, (&raw const now).cast(), size_of_val(&now) as u32) != 0
            // Not every file system knows the first one.
            || SetFileInformationByHandle(handle, FileDispositionInfo, (&raw const later).cast(), size_of_val(&later) as u32) != 0
        {
            return Ok(());
        }
    }
    Err(io::Error::last_os_error())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    InUse,
    /// A link or a folder has the name of our file.
    NotAFile,
    Failed,
}

/// Delete one file. Fine when it is not there.
pub(crate) fn delete(path: &Path) -> std::result::Result<(), Why> {
    let why = |e: io::Error| match e.raw_os_error().map(|c| c as u32) {
        Some(ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED) => Why::InUse,
        _ => Why::Failed,
    };
    let f = match open(path, DELETE | FILE_READ_ATTRIBUTES, ALL) {
        Ok(f) => f,
        Err(e) if missing(&e) => return Ok(()),
        Err(e) => return Err(why(e)),
    };
    let attributes = f.metadata().map_err(why)?.file_attributes();
    if attributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY) != 0 {
        return Err(Why::NotAFile);
    }
    delete_open(&f).map_err(why)
}

/// Delete a folder of ours if it is empty. A link is never touched. True when it is gone.
pub(crate) fn delete_empty(path: &Path) -> bool {
    let f = match open(path, DELETE | FILE_READ_ATTRIBUTES, ALL) {
        Ok(f) => f,
        Err(e) => return missing(&e),
    };
    f.metadata().is_ok_and(|m| {
        m.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
            == FILE_ATTRIBUTE_DIRECTORY
    }) && delete_open(&f).is_ok()
}

/// Delete `files` (paths with `/`) below `root`, then the folders they were in and `root`, as far
/// as they are empty. Returns the files that stayed.
pub(crate) fn delete_listed<'a>(root: &Path, files: impl Iterator<Item = &'a str>) -> Vec<(PathBuf, Why)> {
    let mut left = Vec::new();
    let mut folders = std::collections::BTreeSet::new();
    for file in files {
        let mut linked = !plain_folder(root);
        let mut parent = file;
        let mut parents = Vec::new();
        while let Some((p, _)) = parent.rsplit_once('/') {
            parents.push(p);
            parent = p;
        }
        for p in parents.iter().rev() {
            linked |= !plain_folder(&join(root, p));
            folders.insert(p.to_string());
        }
        let path = join(root, file);
        if linked {
            left.push((path, Why::NotAFile));
        } else if let Err(why) = delete(&path) {
            left.push((path, why));
        }
    }
    // The longer path of two that begin alike comes last, so backwards means from the inside out.
    for f in folders.iter().rev() {
        delete_empty(&join(root, f));
    }
    delete_empty(root);
    left
}

/// Hold a folder in its place without asking who may write to it. An error for a link.
pub(crate) fn hold_plain(path: &Path) -> Result<Option<File>> {
    hold(path, &secure::ANY, false)
}

/// Not a link. A folder that is not there is fine.
pub(crate) fn plain_folder(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            m.file_attributes() & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
                == FILE_ATTRIBUTE_DIRECTORY
        }
        Err(e) => missing(&e),
    }
}

/// Write a new file and make sure it is on the disk. Never replaces anything.
pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = File::options().write(true).create_new(true).share_mode(0).open(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// Replace a small file in one go: afterwards there is the old one or the new one.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let new = path.with_file_name(format!("{}.new", path.file_name().unwrap_or_default().to_string_lossy()));
    delete(&new).map_err(|w| io::Error::other(format!("{w:?}")))?;
    write_new(&new, bytes)?;
    fs::rename(&new, path)
}

/// Move a folder or file. Scanners like to look into new files, so it is tried for a while.
pub(crate) fn rename(from: &Path, to: &Path, patience: Duration) -> io::Result<()> {
    let start = Instant::now();
    loop {
        // `fs::rename` would replace a file or an empty folder.
        if there(to) {
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists", to.display())));
        }
        match fs::rename(from, to) {
            Err(e)
                if start.elapsed() < patience
                    && matches!(
                        e.raw_os_error().map(|c| c as u32),
                        Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION)
                    ) =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

/// Does one of these programs run (or is it held by someone)? A folder can be moved although a
/// program in it runs, but Windows lets nobody write to a running program.
pub(crate) fn runs<'a>(root: &Path, mut files: impl Iterator<Item = &'a str>) -> bool {
    files.any(|f| {
        let lower = f.to_ascii_lowercase();
        (lower.ends_with(".exe") || lower.ends_with(".dll"))
            && File::options()
                .write(true)
                .share_mode(ALL)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .open(join(root, f))
                .is_err_and(|e| e.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32))
    })
}

/// A number nobody can guess, for names that must not be waited for.
pub(crate) fn random() -> String {
    use std::hash::{BuildHasher, Hasher};
    let one = || std::collections::hash_map::RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", one(), one())
}

/// The same with digits only.
pub(crate) fn random_digits() -> String {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish().to_string()
}
