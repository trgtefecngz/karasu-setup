//! Windows itself: the list of installed apps, scheduled tasks, the restart and shortcuts.

use crate::places::system_dir;
use crate::secure::wide;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS};
use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_DELAY_UNTIL_REBOOT};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyExW, RegDeleteValueW, RegEnumValueW, RegFlushKey, RegLoadAppKeyW,
    RegOpenKeyExW, RegSetValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_ALL_ACCESS, KEY_READ,
    KEY_WOW64_64KEY, REG_DWORD, REG_SZ,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value {
    Text(String),
    Number(u32),
}

/// The values of one app in Windows' list.
pub type Values = BTreeMap<String, Value>;

/// What the rest of the code asks of Windows. `key` is the name of the app's entry.
pub trait System {
    fn entry(&self, key: &str) -> io::Result<Option<Values>>;
    fn set_entry(&self, key: &str, values: &Values) -> io::Result<()>;
    fn delete_entry(&self, key: &str) -> io::Result<()>;
    /// The task as XML; `None` only when it is known that there is none.
    fn task(&self, name: &str) -> io::Result<Option<String>>;
    fn delete_task(&self, name: &str) -> io::Result<()>;
    /// `scratch` is a folder only administrators can write to.
    fn create_task(&self, name: &str, xml: &str, scratch: &Path) -> io::Result<()>;
    /// Have Windows delete this file or empty folder when it starts the next time.
    fn delete_at_restart(&self, path: &Path) -> io::Result<()>;
}

/// The list of installed apps below a registry key of our choice.
pub struct Registry {
    root: HKEY,
    owned: bool,
}

// SAFETY: a registry handle may be used from any thread.
unsafe impl Send for Registry {}
// SAFETY: the same.
unsafe impl Sync for Registry {}

const LIST: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";

fn done(code: u32) -> io::Result<()> {
    if code == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: opened by us and closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

impl Registry {
    pub fn real() -> Registry {
        Registry { root: HKEY_LOCAL_MACHINE, owned: false }
    }

    /// A registry in a file, seen by nobody else. For tests and the trial build.
    pub fn in_file(path: &Path) -> io::Result<Registry> {
        let mut root = null_mut();
        // SAFETY: a NUL-terminated path and a valid out pointer.
        done(unsafe { RegLoadAppKeyW(wide(path).as_ptr(), &mut root, KEY_ALL_ACCESS, 0, 0) })?;
        Ok(Registry { root, owned: true })
    }

    fn open(&self, key: &str) -> io::Result<Option<Key>> {
        let mut out = null_mut();
        let path = wide(format!(r"{LIST}\{key}"));
        // SAFETY: a live root, a NUL-terminated path and a valid out pointer.
        match unsafe { RegOpenKeyExW(self.root, path.as_ptr(), 0, KEY_READ | KEY_WOW64_64KEY, &mut out) } {
            ERROR_FILE_NOT_FOUND => Ok(None),
            code => done(code).map(|()| Some(Key(out))),
        }
    }

    fn read(&self, key: &str) -> io::Result<Option<Values>> {
        let Some(k) = self.open(key)? else { return Ok(None) };
        let mut values = Values::new();
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut data = [0u16; 2048];
            let (mut n, mut size, mut kind) = (name.len() as u32, size_of_val(&data) as u32, 0);
            // SAFETY: valid buffers with their sizes.
            let code = unsafe {
                RegEnumValueW(k.0, i, name.as_mut_ptr(), &mut n, null(), &mut kind, data.as_mut_ptr().cast(), &mut size)
            };
            if code == ERROR_NO_MORE_ITEMS {
                break;
            }
            // Something larger than all of ours is not ours.
            if code == ERROR_MORE_DATA {
                continue;
            }
            done(code)?;
            let name = String::from_utf16_lossy(&name[..n as usize]);
            let data = &data[..size as usize / 2];
            match kind {
                REG_SZ => {
                    let end = data.iter().position(|&c| c == 0).unwrap_or(data.len());
                    values.insert(name, Value::Text(String::from_utf16_lossy(&data[..end])));
                }
                REG_DWORD if data.len() == 2 => {
                    values.insert(name, Value::Number(u32::from(data[0]) | u32::from(data[1]) << 16));
                }
                _ => {}
            }
        }
        Ok(Some(values))
    }

    fn write(&self, key: &str, values: &Values) -> io::Result<()> {
        let mut out = null_mut();
        let path = wide(format!(r"{LIST}\{key}"));
        // SAFETY: a live root, a NUL-terminated path and valid out pointers.
        done(unsafe {
            RegCreateKeyExW(self.root, path.as_ptr(), 0, null(), 0, KEY_ALL_ACCESS | KEY_WOW64_64KEY, null(), &mut out, null_mut())
        })?;
        let k = Key(out);
        for name in self.read(key)?.unwrap_or_default().keys().filter(|n| !values.contains_key(*n)) {
            // SAFETY: a live key and a NUL-terminated name.
            done(unsafe { RegDeleteValueW(k.0, wide(name).as_ptr()) })?;
        }
        for (name, value) in values {
            let (kind, bytes): (u32, Vec<u8>) = match value {
                Value::Text(t) => (REG_SZ, wide(t).iter().flat_map(|c| c.to_le_bytes()).collect()),
                Value::Number(n) => (REG_DWORD, n.to_le_bytes().to_vec()),
            };
            // SAFETY: a live key, a NUL-terminated name and a buffer with its size.
            done(unsafe {
                RegSetValueExW(k.0, wide(name).as_ptr(), 0, kind, bytes.as_ptr(), bytes.len() as u32)
            })?;
        }
        // On the disk before the journal says that everything is done.
        // SAFETY: a live key.
        done(unsafe { RegFlushKey(k.0) })
    }

    /// Only the entry itself. One with keys below it, which we never make, stays.
    fn delete(&self, key: &str) -> io::Result<()> {
        let path = wide(format!(r"{LIST}\{key}"));
        // SAFETY: a live root and a NUL-terminated path.
        match unsafe { RegDeleteKeyExW(self.root, path.as_ptr(), KEY_WOW64_64KEY, 0) } {
            ERROR_FILE_NOT_FOUND => Ok(()),
            0 => {
                // On the disk before the setup it named is deleted.
                let list = self.open("")?;
                // SAFETY: a live key.
                list.map_or(Ok(()), |k| done(unsafe { RegFlushKey(k.0) }))
            }
            code => done(code),
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: loaded by us and closed once.
            unsafe { RegCloseKey(self.root) };
        }
    }
}

/// This PC.
pub struct Windows(pub Registry);

impl System for Windows {
    fn entry(&self, key: &str) -> io::Result<Option<Values>> {
        self.0.read(key)
    }
    fn set_entry(&self, key: &str, values: &Values) -> io::Result<()> {
        self.0.write(key, values)
    }
    fn delete_entry(&self, key: &str) -> io::Result<()> {
        self.0.delete(key)
    }

    fn task(&self, name: &str) -> io::Result<Option<String>> {
        match schtasks(&["/Query", "/TN", name, "/XML"]) {
            Ok(xml) => Ok(Some(xml)),
            // The text for "there is none" comes in the language of Windows. The Task Scheduler
            // keeps every task as a file as well.
            Err(e) => match system_dir().join("Tasks").join(name).try_exists() {
                Ok(false) => Ok(None),
                Ok(true) => Err(e),
                Err(e) => Err(e),
            },
        }
    }
    fn delete_task(&self, name: &str) -> io::Result<()> {
        schtasks(&["/Delete", "/TN", name, "/F"]).map(|_| ())
    }
    fn create_task(&self, name: &str, xml: &str, scratch: &Path) -> io::Result<()> {
        let file = scratch.join(TASK_FILE);
        let text: Vec<u8> =
            [0xFEFF].into_iter().chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        let _ = crate::files::delete(&file);
        crate::files::write_new(&file, &text)?;
        let made = schtasks(&["/Create", "/TN", name, "/XML", &file.display().to_string()]);
        let _ = crate::files::delete(&file);
        made.map(|_| ())
    }

    fn delete_at_restart(&self, path: &Path) -> io::Result<()> {
        // SAFETY: a NUL-terminated path; no target means deletion.
        if unsafe { MoveFileExW(wide(path).as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Lies in the folder of the work while a task is made.
pub(crate) const TASK_FILE: &str = "task.xml";

fn schtasks(args: &[&str]) -> io::Result<String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new(system_dir().join("schtasks.exe"))
        .args(args)
        // Nothing from the user's environment.
        .env_clear()
        .env("SystemRoot", crate::places::windows_dir())
        .current_dir(system_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "schtasks {}: {}",
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    // UTF-16 on some systems; the parts we look for are plain ASCII.
    Ok(String::from_utf8_lossy(&out.stdout).replace('\0', ""))
}

/// Windows for tests and the trial build: the registry is a file, tasks are files, and nothing is
/// ever left to a restart except as a line of text.
pub struct Pretend {
    registry: Registry,
    pub folder: PathBuf,
}

impl Pretend {
    pub fn new(folder: &Path) -> io::Result<Pretend> {
        std::fs::create_dir_all(folder)?;
        Ok(Pretend { registry: Registry::in_file(&folder.join("registry"))?, folder: folder.into() })
    }
    fn task_file(&self, name: &str) -> PathBuf {
        self.folder.join(format!("{name}.xml"))
    }
}

impl System for Pretend {
    fn entry(&self, key: &str) -> io::Result<Option<Values>> {
        self.registry.read(key)
    }
    fn set_entry(&self, key: &str, values: &Values) -> io::Result<()> {
        self.registry.write(key, values)
    }
    fn delete_entry(&self, key: &str) -> io::Result<()> {
        self.registry.delete(key)
    }
    fn task(&self, name: &str) -> io::Result<Option<String>> {
        match std::fs::read_to_string(self.task_file(name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            other => other.map(Some),
        }
    }
    fn delete_task(&self, name: &str) -> io::Result<()> {
        std::fs::remove_file(self.task_file(name))
    }
    fn create_task(&self, name: &str, xml: &str, _: &Path) -> io::Result<()> {
        crate::files::write_new(&self.task_file(name), xml.as_bytes())
    }
    fn delete_at_restart(&self, path: &Path) -> io::Result<()> {
        use io::Write;
        let mut f = std::fs::File::options()
            .append(true)
            .create(true)
            .open(self.folder.join("at-restart.txt"))?;
        writeln!(f, "{}", path.display())
    }
}

// The two COM interfaces of a shortcut, as far as we use them: every entry before the ones we
// call has to be there, in the order of ShObjIdl_core.h and ObjIdl.h.
const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x00021401_0000_0000_c000_000000000046);
const IID_SHELL_LINK_W: GUID = GUID::from_u128(0x000214f9_0000_0000_c000_000000000046);
const IID_PERSIST_FILE: GUID = GUID::from_u128(0x0000010b_0000_0000_c000_000000000046);

type Text = unsafe extern "system" fn(*mut c_void, *const u16) -> i32;

#[repr(C)]
struct Unknown {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct ShellLink {
    base: Unknown,
    get_path: usize,
    get_id_list: usize,
    set_id_list: usize,
    get_description: usize,
    set_description: Text,
    get_working_directory: usize,
    set_working_directory: Text,
    get_arguments: usize,
    set_arguments: usize,
    get_hotkey: usize,
    set_hotkey: usize,
    get_show_cmd: usize,
    set_show_cmd: usize,
    get_icon_location: usize,
    set_icon_location: usize,
    set_relative_path: usize,
    resolve: usize,
    set_path: Text,
}

#[repr(C)]
struct PersistFile {
    base: Unknown,
    get_class_id: usize,
    is_dirty: usize,
    load: usize,
    save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> i32,
}

struct Com(*mut c_void);

impl Com {
    fn table<T>(&self) -> *const T {
        // SAFETY: a live COM object begins with the address of its table.
        unsafe { *self.0.cast::<*const T>() }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: a live COM object, released once.
        unsafe { ((*self.table::<Unknown>()).release)(self.0) };
    }
}

/// Write a shortcut to `target` at `at`, in a thread of its own because of COM.
pub(crate) fn shortcut(at: &Path, target: &Path, about: &str) -> io::Result<()> {
    let hr = |code: i32| {
        if code < 0 { Err(io::Error::from_raw_os_error(code)) } else { Ok(()) }
    };
    let folder = target.parent().map(wide).unwrap_or_else(|| vec![0]);
    let (at, target, about) = (wide(at), wide(target), wide(about));
    let work = move || -> io::Result<()> {
        // SAFETY: COM is started and ended on this thread, the objects are released before it
        // ends, every text ends with NUL, and the tables above match the interfaces asked for.
        unsafe {
            hr(CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32))?;
            let made = (|| {
                let mut p = null_mut();
                hr(CoCreateInstance(&CLSID_SHELL_LINK, null_mut(), CLSCTX_INPROC_SERVER, &IID_SHELL_LINK_W, &mut p))?;
                let link = Com(p);
                let t = link.table::<ShellLink>();
                hr(((*t).set_path)(link.0, target.as_ptr()))?;
                hr(((*t).set_working_directory)(link.0, folder.as_ptr()))?;
                hr(((*t).set_description)(link.0, about.as_ptr()))?;
                let mut p = null_mut();
                hr(((*t).base.query)(link.0, &IID_PERSIST_FILE, &mut p))?;
                let file = Com(p);
                hr(((*file.table::<PersistFile>()).save)(file.0, at.as_ptr(), 1))
            })();
            CoUninitialize();
            made
        }
    };
    std::thread::spawn(work).join().map_err(|_| io::Error::other("the shortcut thread failed"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_written_replaced_and_deleted() {
        let t = tempfile::tempdir().unwrap();
        let s = Pretend::new(t.path()).unwrap();
        assert_eq!(s.entry("a").unwrap(), None);
        s.delete_entry("a").unwrap();
        let mut v = Values::from([
            ("DisplayName".into(), Value::Text("Karasu ığş".into())),
            ("Empty".into(), Value::Text(String::new())),
            ("Size".into(), Value::Number(0x0102_0304)),
        ]);
        s.set_entry("a", &v).unwrap();
        s.set_entry("b", &v).unwrap();
        assert_eq!(s.entry("a").unwrap().as_ref(), Some(&v));
        v.remove("Size");
        v.insert("DisplayName".into(), Value::Text("x".into()));
        s.set_entry("a", &v).unwrap();
        assert_eq!(s.entry("a").unwrap(), Some(v));
        s.delete_entry("a").unwrap();
        assert_eq!(s.entry("a").unwrap(), None);
        assert!(s.entry("b").unwrap().is_some());
    }

    #[test]
    fn a_shortcut_names_its_target() {
        let t = tempfile::tempdir().unwrap();
        let at = t.path().join("x.lnk");
        shortcut(&at, &t.path().join("Some App.exe"), "about").unwrap();
        let bytes = std::fs::read(&at).unwrap();
        let name: Vec<u8> = "Some App.exe".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(bytes.windows(name.len()).any(|w| w == name));
    }

    #[test]
    fn a_task_that_is_not_there_is_known_to_be_missing() {
        // Only asks the real Task Scheduler.
        let t = tempfile::tempdir().unwrap();
        let s = Windows(Registry::in_file(&t.path().join("r")).unwrap());
        // Without administrator rights the folder of the tasks may not be readable: then it is
        // an error, never "there is none" by mistake.
        if let Ok(found) = s.task("Karasu no such task") {
            assert_eq!(found, None);
        }
    }
}
