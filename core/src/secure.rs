//! Folders only administrators can have written to. Taken over from Karasu DPI, where it was
//! audited, and shortened: here an untrusted folder always ends the work.

use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{LocalFree, ERROR_ALREADY_EXISTS, HANDLE};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::{
    AclSizeInformation, GetAce, GetAclInformation, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
    ACL_SIZE_INFORMATION, DACL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION,
    SECURITY_ATTRIBUTES,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
};

/// FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_WRITE_EA | FILE_DELETE_CHILD | DELETE | WRITE_DAC |
/// WRITE_OWNER | GENERIC_WRITE | GENERIC_ALL
const WRITE: u32 =
    0x2 | 0x4 | 0x10 | 0x40 | 0x1_0000 | 0x4_0000 | 0x8_0000 | 0x4000_0000 | 0x1000_0000;

/// How our folders are made and judged.
#[derive(Debug, Clone, Copy)]
pub struct Rules {
    /// Everybody may read and start what is in it.
    pub open: &'static str,
    /// Administrators and Windows only.
    pub private: &'static str,
    pub also: Also,
    pub forbidden: u32,
}

/// Whom to trust besides SYSTEM and Administrators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Also {
    Nobody,
    /// For tests: the user they run as, who then stands for the administrator.
    User(&'static str),
    Anybody,
}

pub const RULES: Rules = Rules {
    open: "O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;GRGX;;;BU)",
    private: "O:BAD:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
    also: Also::Nobody,
    forbidden: WRITE,
};

/// For the trial build, whose folders belong to the user. Links are refused all the same.
pub const ANY: Rules = Rules { open: "", private: "", also: Also::Anybody, forbidden: 0 };

pub(crate) fn wide(p: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    p.as_ref().encode_wide().chain([0]).collect()
}

/// Create a folder with these rights. False when something is there already.
pub(crate) fn create(path: &Path, sddl: &str) -> io::Result<bool> {
    let mut sd = null_mut();
    if !sddl.is_empty() {
        // SAFETY: NUL-terminated text and a valid out pointer.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide(sddl).as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    // SAFETY: valid path and attributes; the descriptor is freed once, after its use.
    let made = unsafe {
        let made = CreateDirectoryW(wide(path).as_ptr(), &sa);
        let error = io::Error::last_os_error();
        LocalFree(sd as _);
        if made != 0 { Ok(true) } else { Err(error) }
    };
    match made {
        Err(e) if e.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) => Ok(false),
        other => other,
    }
}

fn sid_text(sid: *mut c_void) -> Option<String> {
    let mut p: *mut u16 = null_mut();
    // SAFETY: a SID from Windows; the text ends with NUL and is freed as documented.
    unsafe {
        if sid.is_null() || ConvertSidToStringSidW(sid, &mut p) == 0 || p.is_null() {
            return None;
        }
        let len = (0..).take_while(|&i| *p.add(i) != 0).count();
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        LocalFree(p as _);
        Some(s)
    }
}

/// SYSTEM and Administrators.
fn admin(sid: &str) -> bool {
    sid == "S-1-5-18" || sid == "S-1-5-32-544"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    Trusted,
    Link,
    Untrusted,
}

/// What `f`, opened without following links, stands for.
pub(crate) fn folder(f: &File, rules: &Rules) -> io::Result<Look> {
    let attributes = f.metadata()?.file_attributes();
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 || attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        return Ok(Look::Link);
    }
    let (owner, written) = rights(f, rules)?;
    Ok(if owner && !written { Look::Trusted } else { Look::Untrusted })
}

/// Does an administrator own it, and may anyone else do something forbidden?
fn rights(f: &File, rules: &Rules) -> io::Result<(bool, bool)> {
    let forbidden = rules.forbidden;
    let admin = |sid: &str| admin(sid) || matches!(rules.also, Also::User(u) if u == sid);
    let (mut owner, mut dacl, mut sd) = (null_mut(), null_mut::<ACL>(), null_mut());
    // SAFETY: a live handle and valid out pointers; the descriptor is freed below.
    let code = unsafe {
        GetSecurityInfo(
            f.as_raw_handle() as HANDLE,
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut dacl,
            null_mut(),
            &mut sd,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    let by_admin = rules.also == Also::Anybody || sid_text(owner).is_some_and(|s| admin(&s));
    // No list at all allows everything to everyone.
    let mut other = dacl.is_null();
    if !dacl.is_null() {
        // SAFETY: the list lies in the descriptor, which is alive; Windows gives the count.
        unsafe {
            let mut size: ACL_SIZE_INFORMATION = std::mem::zeroed();
            if GetAclInformation(
                dacl,
                (&raw mut size).cast(),
                size_of::<ACL_SIZE_INFORMATION>() as u32,
                AclSizeInformation,
            ) == 0
            {
                size.AceCount = 0;
                other = true;
            }
            for i in 0..size.AceCount {
                let mut ace: *mut c_void = null_mut();
                if GetAce(dacl, i, &mut ace) == 0 || ace.is_null() {
                    other = true;
                    continue;
                }
                let head = &*ace.cast::<ACE_HEADER>();
                match head.AceType {
                    0 if usize::from(head.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>() => {
                        let allowed = &*ace.cast::<ACCESS_ALLOWED_ACE>();
                        let sid = (&raw const allowed.SidStart).cast_mut().cast();
                        other |= allowed.Mask & forbidden != 0
                            // TrustedInstaller and CREATOR OWNER, as Windows' own folders have.
                            && !sid_text(sid).is_some_and(|s| {
                                admin(&s) || s.starts_with("S-1-5-80-") || s == "S-1-3-0"
                            });
                    }
                    // Denials take nothing away from us.
                    1 => {}
                    // Kinds we cannot read may allow anything.
                    _ => other |= forbidden != 0,
                }
            }
        }
    }
    // SAFETY: allocated by GetSecurityInfo.
    unsafe { LocalFree(sd as _) };
    Ok((by_admin, other))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files;

    /// As in the real rules, but a test cannot make a folder that belongs to Administrators.
    const NEARLY: Rules = Rules {
        open: "D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;GRGX;;;BU)",
        private: "D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)",
        also: Also::Anybody,
        ..RULES
    };

    #[test]
    fn who_may_write_decides() {
        let t = tempfile::tempdir().unwrap();
        let (good, bad) = (t.path().join("good"), t.path().join("bad"));
        assert!(create(&good, NEARLY.open).unwrap());
        assert!(!create(&good, NEARLY.open).unwrap());
        assert!(create(&bad, "D:PAI(A;OICI;FA;;;BA)(A;OICI;GRGX;;;BU)(A;;0x4;;;BU)").unwrap());
        let look = |p: &Path, r: &Rules| folder(&files::peek(p).unwrap(), r).unwrap();
        assert_eq!(look(&good, &NEARLY), Look::Trusted);
        assert_eq!(look(&bad, &NEARLY), Look::Untrusted);
        // The owner is the user of the test.
        assert_eq!(look(&good, &RULES), Look::Untrusted);
        assert_eq!(look(t.path(), &NEARLY), Look::Untrusted);
        assert_eq!(look(t.path(), &ANY), Look::Trusted);
    }
}
