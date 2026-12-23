//! Where everything is. A test or the trial build has folders of its own.

use crate::definition::Definition;
use crate::secure::{Rules, RULES};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;

pub struct Places {
    pub program_files: PathBuf,
    pub program_data: PathBuf,
    pub start_menu: PathBuf,
    /// From here down to the Start menu every folder has to be a real one.
    pub start_menu_top: PathBuf,
    pub rules: Rules,
    /// How long a folder may be busy, with a virus scanner for example, before we give up.
    pub patience: Duration,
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
    /// The folders of this PC, on the drive Windows is on, as the apps have them. Windows' own
    /// way to ask for them (`SHGetKnownFolderPath`) goes by the environment.
    pub fn real() -> Places {
        let windows = windows_dir();
        let drive = windows.ancestors().last().unwrap_or(&windows).to_path_buf();
        let data = drive.join("ProgramData");
        Places {
            program_files: drive.join("Program Files"),
            start_menu: join(&data, "Microsoft/Windows/Start Menu/Programs"),
            start_menu_top: data.clone(),
            program_data: data,
            rules: RULES,
            patience: Duration::from_secs(3),
        }
    }

    /// Everything below one folder that belongs to the user.
    pub fn below(root: &Path) -> io::Result<Places> {
        let places = Places {
            program_files: root.join("Program Files"),
            program_data: root.join("ProgramData"),
            start_menu: join(root, "Start Menu/Programs"),
            start_menu_top: root.join("Start Menu"),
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

/// The little Windows itself needs, for us and for what we start. None of it from the user.
pub(crate) fn environment() -> [(&'static str, OsString); 8] {
    let windows = windows_dir();
    let drive = windows.ancestors().last().unwrap_or(&windows).to_path_buf();
    [
        ("SystemRoot", windows.clone().into()),
        ("windir", windows.clone().into()),
        ("SystemDrive", drive.display().to_string().trim_end_matches('\\').into()),
        ("ProgramData", drive.join("ProgramData").into()),
        ("ProgramFiles", drive.join("Program Files").into()),
        ("PATH", system_dir().into()),
        ("TEMP", windows.join("Temp").into()),
        ("TMP", windows.join("Temp").into()),
    ]
}

/// Replace the environment by the little Windows itself needs. Programs without administrator
/// rights can set these variables for us, and parts of Windows look for folders in them.
pub fn clean_environment() {
    let names: Vec<_> = std::env::vars_os().map(|(name, _)| name).collect();
    for name in names {
        // The current folder of each drive, such as `=C:`, cannot be set this way.
        if !name.is_empty() && !name.to_string_lossy().contains('=') {
            std::env::remove_var(name);
        }
    }
    for (name, value) in environment() {
        std::env::set_var(name, value);
    }
}

/// `path` has `/` between its parts, which were checked to be names.
pub fn join(base: &Path, path: &str) -> PathBuf {
    path.split('/').fold(base.to_path_buf(), |p, part| p.join(part))
}
