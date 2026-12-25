//! Where the running setup has its package from. Never from a path in the folder it was
//! downloaded to: between the start and the reading another program could exchange the file.
//! What lies in the exe itself is read from memory, where Windows has put it.

use karasu_setup_core::places::Places;
use karasu_setup_core::Stop;
use std::borrow::Cow;
use windows_sys::Win32::System::LibraryLoader::{
    FindResourceW, GetModuleHandleW, LoadResource, LockResource, SizeofResource,
};

pub struct Source {
    pub package: Cow<'static, [u8]>,
    /// The setup without a package; there when this one was downloaded.
    pub setup: Option<Vec<u8>>,
}

/// Raw data in the exe, put there by `pack`.
fn inside(name: &str) -> Option<&'static [u8]> {
    const RCDATA: *const u16 = 10 as *const u16;
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: a NUL-terminated name and the documented number of the kind. The bytes belong to
    // the loaded exe and stay as long as the process.
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        let found = FindResourceW(module, name.as_ptr(), RCDATA);
        if found.is_null() {
            return None;
        }
        let size = SizeofResource(module, found) as usize;
        let data = LockResource(LoadResource(module, found)).cast::<u8>();
        (!data.is_null() && size > 0).then(|| std::slice::from_raw_parts(data, size))
    }
}

/// The setup that stays, when it and the package are what `pack` put in.
fn unpack(package: &[u8], packed: &[u8], sums: Option<&[u8]>) -> Result<Vec<u8>, Stop> {
    let damaged = |s: &str| Stop::Damaged(s.to_string());
    let setup = miniz_oxide::inflate::decompress_to_vec_with_limit(packed, 1 << 28)
        .map_err(|_| damaged("the setup in it"))?;
    if sums != Some(karasu_setup_core::package::sums(package, &setup).as_bytes()) {
        return Err(damaged("its checksum"));
    }
    Ok(setup)
}

pub fn find(places: &Places) -> Result<Source, Stop> {
    if let (Some(package), Some(setup)) = (inside("PACKAGE"), inside("SETUP")) {
        // Packed only to keep the download small. Nobody can change it here.
        let setup = unpack(package, setup, inside("SUMS"))?;
        return Ok(Source { package: Cow::Borrowed(package), setup: Some(setup) });
    }
    let damaged = |s: &str| Stop::Damaged(s.to_string());
    // Only from the folder that only administrators can write to.
    let full = |p: std::path::PathBuf| std::fs::canonicalize(p).ok();
    let exe = std::env::current_exe().ok().and_then(full).ok_or_else(|| damaged("no path"))?;
    let folder = exe.parent().ok_or_else(|| damaged("no folder"))?;
    if folder.parent().map(std::path::Path::to_path_buf) != full(places.setup()) {
        return Err(damaged("it has no package"));
    }
    let package = std::fs::read(folder.join(karasu_setup_core::install::OWN_PACKAGE))
        .map_err(|_| damaged("its package is missing"))?;
    Ok(Source { package: Cow::Owned(package), setup: None })
}

/// The folder a trial works in: around the installed copy, or beside the downloaded one.
#[cfg(feature = "trial")]
pub fn trial_root() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let above: Vec<_> = exe.ancestors().collect();
    let name = |i: usize| above.get(i).and_then(|p| p.file_name()).unwrap_or_default();
    if name(2) == "Setup" && name(3) == "Karasu" && name(4) == "Program Files" {
        return above.get(5).map(|p| p.to_path_buf());
    }
    Some(exe.parent()?.join("Trial PC"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_changed_bit_is_found() {
        let (package, setup) = (b"KARASU1\n name Karasu DPI and more".to_vec(), b"the setup that stays ".repeat(20));
        let packed = miniz_oxide::deflate::compress_to_vec(&setup, 9);
        let sums = karasu_setup_core::package::sums(&package, &setup).into_bytes();
        assert_eq!(unpack(&package, &packed, Some(&sums)).unwrap(), setup);
        assert!(matches!(unpack(&package, &packed, None), Err(Stop::Damaged(_))));
        let parts = [&package, &packed, &sums];
        for (which, part) in parts.iter().enumerate() {
            for bit in 0..part.len() * 8 {
                let mut now = parts.map(Vec::clone);
                now[which][bit / 8] ^= 1 << (bit % 8);
                match unpack(&now[0], &now[1], Some(&now[2])) {
                    Err(Stop::Damaged(_)) => {}
                    // A bit after the end of the packed data means nothing.
                    Ok(s) => assert!(which == 1 && s == setup, "{which} {bit}"),
                    Err(e) => panic!("{e:?}"),
                }
            }
        }
    }
}
