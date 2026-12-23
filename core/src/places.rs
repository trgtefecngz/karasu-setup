//! Where everything is. A test or the trial build has folders of its own.

use crate::definition::Definition;
use crate::secure::{Rules, RULES};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_ProgramData, FOLDERID_ProgramFiles, SHGetKnownFolderPath,
    KF_FLAG_DEFAULT,
};

pub struct Places {
    pub program_files: PathBuf,
    pub program_data: PathBuf,
    pub start_menu: PathBuf,
    pub rules: Rules,
    /// How long a folder may be busy, with a virus scanner for example, before we give up.
    pub patience: Duration,
}

fn known(id: *const windows_sys::core::GUID) -> io::Result<PathBuf> {
    let mut text = std::ptr::null_mut();
    // SAFETY: a valid folder id and out pointer; the text ends with NUL and is freed as documented.
    unsafe {
        let code = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT as u32, std::ptr::null_mut(), &mut text);
        let path = if code == 0 && !text.is_null() {
            let len = (0..).take_while(|&i| *text.add(i) != 0).count();
            Ok(PathBuf::from(String::from_utf16_lossy(std::slice::from_raw_parts(text, len))))
        } else {
            Err(io::Error::from_raw_os_error(code))
        };
        windows_sys::Win32::System::Com::CoTaskMemFree(text.cast());
        path
    }
}

/// The Windows folder. Not from the environment, which the user's programs can change.
pub fn windows_dir() -> PathBuf {
    let mut buf = [0u16; 260];
    // SAFETY: valid buffer and length.
    let n = unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n > buf.len() {
        return PathBuf::from(r"C:\Windows");
    }
    PathBuf::from(String::from_utf16_lossy(&buf[..n]))
}

pub fn system_dir() -> PathBuf {
    windows_dir().join("System32")
}

impl Places {
    /// The folders of this PC.
    pub fn real() -> io::Result<Places> {
        Ok(Places {
            program_files: known(&FOLDERID_ProgramFiles)?,
            program_data: known(&FOLDERID_ProgramData)?,
            start_menu: known(&FOLDERID_CommonPrograms)?,
            rules: RULES,
            patience: Duration::from_secs(3),
        })
    }

    /// Everything below one folder that belongs to the user.
    pub fn below(root: &Path) -> io::Result<Places> {
        let places = Places {
            program_files: root.join("Program Files"),
            program_data: root.join("ProgramData"),
            start_menu: root.join("Start Menu"),
            rules: crate::secure::ANY,
            patience: Duration::from_millis(300),
        };
        for p in [&places.program_files, &places.program_data, &places.start_menu] {
            std::fs::create_dir_all(p)?;
        }
        Ok(places)
    }

    pub fn base(&self) -> PathBuf {
        self.program_files.join("Karasu")
    }
    /// The installed setups, one folder each.
    pub fn setup(&self) -> PathBuf {
        self.base().join("Setup")
    }
    /// Only administrators may even read here, so nobody can hold a file of ours open.
    pub fn state(&self) -> PathBuf {
        self.setup().join("state")
    }
    pub fn work(&self, id: &str) -> PathBuf {
        self.state().join(id)
    }
    pub fn app(&self, d: &Definition) -> PathBuf {
        self.base().join(&d.name)
    }
    /// The installed setup of one app, which repairs and removes it.
    pub fn own(&self, id: &str) -> PathBuf {
        self.setup().join(id)
    }
    pub fn shortcut(&self, d: &Definition) -> PathBuf {
        self.start_menu.join("Karasu").join(format!("{}.lnk", d.name))
    }
    pub fn data(&self, folder: &str) -> PathBuf {
        join(&self.program_data, folder)
    }
    pub fn program(&self, folder: &str) -> PathBuf {
        join(&self.program_files, folder)
    }
}

/// `path` has `/` between its parts, which were checked to be names.
pub fn join(base: &Path, path: &str) -> PathBuf {
    path.split('/').fold(base.to_path_buf(), |p, part| p.join(part))
}
