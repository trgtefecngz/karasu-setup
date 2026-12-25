//! The files of an app and its definition in one piece. Every file has its SHA-256 beside it: that
//! finds damage, not forgery, for which only a signature would help.

use crate::definition::{safe_path, Definition};
use crate::{Result, Stop};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAGIC: &[u8; 8] = b"KARASU1\n";
/// More than any Karasu app has; keeps a damaged header from asking for all memory.
const MOST: u64 = 1 << 30;

/// What is installed: the definition and the files. Also kept beside the installed setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format: u32,
    pub definition: Definition,
    pub files: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// With `/` between the folders.
    pub path: String,
    pub size: u64,
    pub packed: u64,
    pub sha256: String,
}

impl Manifest {
    pub fn check(&self) -> std::result::Result<(), String> {
        if self.format != 1 {
            return Err(format!("format {} is not known", self.format));
        }
        self.definition.check()?;
        let mut names: Vec<String> = Vec::new();
        for f in &self.files {
            if !safe_path(&f.path) {
                return Err(format!("{} is not a safe name", f.path));
            }
            names.push(f.path.to_ascii_lowercase());
        }
        names.sort();
        // Also a file and a folder of the same name.
        if names.windows(2).any(|w| w[0] == w[1] || w[1].starts_with(&format!("{}/", w[0]))) {
            return Err("a file is there twice".into());
        }
        if !self.files.iter().any(|f| f.path == self.definition.exe) {
            return Err(format!("{} is missing", self.definition.exe));
        }
        if self.files.iter().try_fold(0u64, |a, f| a.checked_add(f.size)).is_none_or(|s| s > MOST) {
            return Err("too large".into());
        }
        Ok(())
    }

    /// The form written to `installed.json` and the journal: without the keys that only the
    /// running setup needs. An older setup would not know them there, which asks for a new
    /// `format`.
    pub(crate) fn stored(&self) -> Manifest {
        let mut m = self.clone();
        m.definition.open_when_done = false;
        m.definition.old_mutex.clear();
        m
    }

    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// The hashes of a downloaded setup: of its package and of the setup it leaves behind, unpacked.
/// The package names the hashes of its files, but nothing in it covers its own head.
pub fn sums(package: &[u8], setup: &[u8]) -> String {
    format!("{}\n{}\n", sha256(package), sha256(setup))
}

pub struct Package<'a> {
    pub manifest: Manifest,
    blob: &'a [u8],
}

pub fn build(definition: Definition, files: &[(String, Vec<u8>)]) -> std::result::Result<Vec<u8>, String> {
    let mut blob = Vec::new();
    let mut items = Vec::new();
    for (path, bytes) in files {
        let packed = miniz_oxide::deflate::compress_to_vec(bytes, 9);
        items.push(Item {
            path: path.clone(),
            size: bytes.len() as u64,
            packed: packed.len() as u64,
            sha256: sha256(bytes),
        });
        blob.extend(packed);
    }
    let manifest = Manifest { format: 1, definition, files: items };
    manifest.check()?;
    let head = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;
    let mut out = MAGIC.to_vec();
    out.extend((head.len() as u32).to_le_bytes());
    out.extend(head);
    out.extend(blob);
    Ok(out)
}

impl<'a> Package<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Package<'a>> {
        let bad = |s: &str| Stop::Damaged(s.to_string());
        let rest = bytes.strip_prefix(MAGIC).ok_or_else(|| bad("not a package"))?;
        let (len, rest) = rest.split_first_chunk::<4>().ok_or_else(|| bad("cut off"))?;
        let len = u32::from_le_bytes(*len) as usize;
        let (head, blob) = rest.split_at_checked(len).ok_or_else(|| bad("cut off"))?;
        let manifest: Manifest = serde_json::from_slice(head).map_err(|e| bad(&e.to_string()))?;
        manifest.check().map_err(|e| bad(&e))?;
        let packed = manifest.files.iter().try_fold(0u64, |a, f| a.checked_add(f.packed));
        if packed != Some(blob.len() as u64) {
            return Err(bad("cut off"));
        }
        Ok(Package { manifest, blob })
    }

    /// One file, checked against its size and SHA-256.
    pub fn file(&self, index: usize) -> Result<Vec<u8>> {
        let f = &self.manifest.files[index];
        let bad = || Stop::Damaged(f.path.clone());
        let start: u64 = self.manifest.files[..index].iter().map(|f| f.packed).sum();
        let packed = &self.blob[start as usize..(start + f.packed) as usize];
        let bytes = miniz_oxide::inflate::decompress_to_vec_with_limit(packed, f.size as usize)
            .map_err(|_| bad())?;
        if bytes.len() as u64 != f.size || sha256(&bytes) != f.sha256 {
            return Err(bad());
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::definition::tests::sample;

    fn files() -> Vec<(String, Vec<u8>)> {
        vec![
            ("karasu-test.exe".into(), vec![7; 5000]),
            ("docs/read me.txt".into(), b"hello".to_vec()),
            ("empty".into(), vec![]),
        ]
    }

    #[test]
    fn round_trip() {
        let bytes = build(sample(), &files()).unwrap();
        let p = Package::open(&bytes).unwrap();
        for (i, (_, want)) in files().iter().enumerate() {
            assert_eq!(&p.file(i).unwrap(), want);
        }
    }

    #[test]
    fn any_damaged_byte_is_found() {
        let good = build(sample(), &files()).unwrap();
        for at in 0..good.len() {
            let mut bytes = good.clone();
            bytes[at] ^= 0x20;
            let whole = Package::open(&bytes).and_then(|p| {
                (0..p.manifest.files.len()).try_for_each(|i| p.file(i).map(|_| ()))
            });
            // A changed letter in a text such as the publisher still gives a valid package.
            if whole.is_ok() {
                assert!(at < 12 + 1500, "byte {at}");
            }
            let _ = Package::open(&good[..at]).map(|_| panic!("cut at {at}"));
        }
    }

    #[test]
    fn names_that_lead_elsewhere_are_refused() {
        for name in ["../x", "a/../x", r"a\b", "C:/x", "/x", "a//b", "x:stream", "KARASU-TEST.EXE", "docs", "empty/x"] {
            let mut f = files();
            f.push((name.into(), vec![1]));
            assert!(build(sample(), &f).is_err(), "{name}");
        }
        assert!(build(sample(), &files()[1..]).is_err());
    }
}
