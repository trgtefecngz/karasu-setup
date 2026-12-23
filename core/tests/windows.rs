//! What Windows itself does, as far as the design depends on it. Only in temporary folders and
//! without administrator rights.

use std::fs::{self, File};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegLoadAppKeyW, HKEY, KEY_ALL_ACCESS,
};

/// A program that runs for a while from `path`.
fn running(path: &Path) -> Child {
    fs::copy(r"C:\Windows\System32\PING.EXE", path).unwrap();
    Command::new(path)
        .args(["-n", "60", "127.0.0.1"])
        .current_dir(r"C:\Windows\System32")
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn stop(mut p: Child) {
    p.kill().unwrap();
    p.wait().unwrap();
}

#[test]
fn a_running_exe_can_be_moved_but_not_deleted() {
    let t = tempfile::tempdir().unwrap();
    let (a, b) = (t.path().join("app"), t.path().join("other"));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let p = running(&a.join("setup.exe"));
    assert!(fs::remove_file(a.join("setup.exe")).is_err());
    let moved = fs::rename(a.join("setup.exe"), b.join("removed-1.exe"));
    let folder = fs::remove_dir(&a);
    let deleted = fs::remove_file(b.join("removed-1.exe"));
    stop(p);
    moved.unwrap();
    folder.unwrap();
    assert!(deleted.is_err());
}

/// Not what one expects: only open files keep a folder in its place, and a running exe is not one.
/// So the move says nothing about whether the app runs; asking to write to its exe does.
#[test]
fn a_folder_with_a_running_exe_moves_and_the_exe_refuses_to_be_written() {
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("app");
    let old = t.path().join("old");
    fs::create_dir(&a).unwrap();
    let write = |p: &Path| {
        File::options().write(true).share_mode(7).open(p).map(|_| ()).map_err(|e| e.raw_os_error())
    };
    let p = running(&a.join("app.exe"));
    let before = write(&a.join("app.exe"));
    let moved = fs::rename(&a, &old);
    let after = write(&old.join("app.exe"));
    let back = fs::rename(&old, &a);
    stop(p);
    moved.unwrap();
    back.unwrap();
    assert_eq!((before, after), (Err(Some(32)), Err(Some(32))));
    write(&a.join("app.exe")).unwrap();
}

#[test]
fn a_reader_blocks_the_move_of_the_folder_and_nothing_breaks() {
    let t = tempfile::tempdir().unwrap();
    let a = t.path().join("app");
    fs::create_dir(&a).unwrap();
    fs::write(a.join("app.exe"), "x").unwrap();
    for share in [FILE_SHARE_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE] {
        let held = File::options().read(true).share_mode(share).open(a.join("app.exe")).unwrap();
        let moved = fs::rename(&a, t.path().join("old"));
        eprintln!("share {share}: {moved:?}");
        assert!(moved.is_err());
        drop(held);
    }
    fs::rename(&a, t.path().join("old")).unwrap();
}

#[test]
fn children_of_a_held_folder_can_be_moved_but_not_the_folder() {
    let t = tempfile::tempdir().unwrap();
    let base = t.path().join("Karasu");
    fs::create_dir_all(base.join("Setup").join("new")).unwrap();
    // Asking for attributes only does not count as opening: the folder could still be moved.
    let hold = |p: &Path| {
        File::options()
            .access_mode(FILE_LIST_DIRECTORY | 0x0002_0000)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(p)
            .unwrap()
    };
    let _a = hold(&base);
    let _b = hold(&base.join("Setup"));
    fs::rename(base.join("Setup").join("new"), base.join("App")).unwrap();
    fs::rename(base.join("App"), base.join("Setup").join("old")).unwrap();
    assert!(fs::rename(&base, t.path().join("x")).is_err());
    assert!(fs::rename(base.join("Setup"), base.join("x")).is_err());
}

#[test]
fn a_private_registry_file_needs_no_rights() {
    let t = tempfile::tempdir().unwrap();
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let file = wide(&t.path().join("hive").display().to_string());
    let (mut root, mut key): (HKEY, HKEY) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: NUL-terminated strings and valid out pointers.
    unsafe {
        assert_eq!(RegLoadAppKeyW(file.as_ptr(), &mut root, KEY_ALL_ACCESS, 0, 0), 0);
        let made = RegCreateKeyExW(
            root,
            wide(r"Software\Karasu.test").as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_ALL_ACCESS,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        );
        assert_eq!(made, 0);
        RegCloseKey(key);
        RegCloseKey(root);
    }
}
