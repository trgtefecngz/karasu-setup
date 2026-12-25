//! `karasu-pack --definition app.toml --files folder --icon app.ico --out folder [--trial]`
//!
//! Makes `<id>-<version>-setup.exe` (with `--trial`: `-pretend-setup.exe`) and its SHA-256. It first builds the setup without a package,
//! with the name and icon of the app, and then puts that and the package into a copy of it.
//! Publishes nothing.

use karasu_setup_core::definition::Definition;
use karasu_setup_core::package::{build, sha256, sums};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows_sys::Win32::System::LibraryLoader::{BeginUpdateResourceW, EndUpdateResourceW, UpdateResourceW};

type Result<T> = std::result::Result<T, String>;

fn on<'a>(p: &'a Path) -> impl FnOnce(std::io::Error) -> String + 'a {
    move |e| format!("{}: {e}", p.display())
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

/// All files below `dir`, by their path with `/`.
fn collect(dir: &Path, before: &str, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir).map_err(on(dir))?.collect::<std::io::Result<_>>().map_err(on(dir))?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let name = e.file_name().into_string().map_err(|_| format!("{}: name", path.display()))?;
        let kind = e.file_type().map_err(on(&path))?;
        if kind.is_symlink() {
            return Err(format!("{} is a link", path.display()));
        } else if kind.is_dir() {
            collect(&path, &format!("{before}{name}/"), out)?;
        } else {
            out.push((format!("{before}{name}"), std::fs::read(&path).map_err(on(&path))?));
        }
    }
    Ok(())
}

fn put_inside(exe: &Path, items: &[(&str, &[u8])]) -> Result<()> {
    const RCDATA: *const u16 = 10 as *const u16;
    // SAFETY: NUL-terminated texts and buffers with their sizes; the handle is ended once.
    unsafe {
        let failed = || format!("{}: {}", exe.display(), std::io::Error::last_os_error());
        let h = BeginUpdateResourceW(wide(exe).as_ptr(), 0);
        if h.is_null() {
            return Err(failed());
        }
        for (name, bytes) in items {
            if UpdateResourceW(h, RCDATA, wide(name).as_ptr(), 0, bytes.as_ptr().cast(), bytes.len() as u32) == 0 {
                let e = failed();
                EndUpdateResourceW(h, 1);
                return Err(e);
            }
        }
        if EndUpdateResourceW(h, 0) == 0 {
            return Err(failed());
        }
    }
    Ok(())
}

fn run() -> Result<PathBuf> {
    let (mut definition, mut files, mut icon, mut out, mut trial) = (None, None, None, None, false);
    let mut args = std::env::args_os().skip(1);
    while let Some(a) = args.next() {
        let slot = match a.to_str() {
            Some("--definition") => &mut definition,
            Some("--files") => &mut files,
            Some("--icon") => &mut icon,
            Some("--out") => &mut out,
            Some("--trial") => {
                trial = true;
                continue;
            }
            _ => return Err(format!("unknown: {}", a.display())),
        };
        *slot = args.next().map(PathBuf::from);
    }
    let need = |p: Option<PathBuf>, what: &str| p.ok_or_else(|| format!("--{what} is missing"));
    let (definition, files, icon, out) =
        (need(definition, "definition")?, need(files, "files")?, need(icon, "icon")?, need(out, "out")?);

    let text = std::fs::read_to_string(&definition).map_err(on(&definition))?;
    let d: Definition = toml::from_str(&text).map_err(|e| format!("{}: {e}", definition.display()))?;
    let mut all = Vec::new();
    collect(&files, "", &mut all)?;
    let package = build(d.clone(), &all)?;

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().ok_or("no project folder")?;
    let icon = std::path::absolute(&icon).map_err(on(&icon))?;
    let mut cargo = Command::new("cargo");
    cargo.current_dir(root).args(["build", "--release", "--locked", "-p", "karasu-setup"]);
    // A folder of its own each: a published setup is never made from the parts of a trial.
    let target = root.join("target").join(if trial { "setup-trial" } else { "setup" });
    cargo.arg("--target-dir").arg(&target);
    if trial {
        cargo.args(["--features", "trial"]);
    }
    // The flags of .cargo/config.toml, which this replaces, and no folder names of this PC.
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let flags = ["-C", "target-feature=+crt-static", &format!("--remap-path-prefix={home}=~"), &format!("--remap-path-prefix={}=.", root.display())].join("\x1f");
    let done = cargo
        .env("CARGO_ENCODED_RUSTFLAGS", flags)
        .env("KARASU_NAME", &d.name)
        .env("KARASU_VERSION", &d.version)
        .env("KARASU_ICON", &icon)
        .status()
        .map_err(|e| format!("cargo: {e}"))?;
    if !done.success() {
        return Err("cargo build failed".into());
    }
    let built = target.join("release").join("karasu-setup.exe");
    let setup = std::fs::read(&built).map_err(on(&built))?;
    let user = home.rsplit('\\').next().unwrap_or_default().to_string();
    for bad in ["VCRUNTIME", "api-ms-win-crt", &format!("Users\\{user}")] {
        if !bad.ends_with('\\') && setup.windows(bad.len()).any(|w| w.eq_ignore_ascii_case(bad.as_bytes())) {
            return Err(format!("the setup contains '{bad}'"));
        }
    }

    std::fs::create_dir_all(&out).map_err(on(&out))?;
    // Not "trial": a version may be called so, and its setup is a real one.
    let name = format!("{}-{}-{}.exe", d.id, d.version, if trial { "pretend-setup" } else { "setup" });
    let exe = out.join(&name);
    std::fs::write(&exe, &setup).map_err(on(&exe))?;
    let packed = miniz_oxide::deflate::compress_to_vec(&setup, 9);
    put_inside(&exe, &[("PACKAGE", &package), ("SETUP", &packed), ("SUMS", sums(&package, &setup).as_bytes())])?;
    let hash = sha256(&std::fs::read(&exe).map_err(on(&exe))?);
    let sum = out.join(format!("{name}.sha256"));
    std::fs::write(&sum, format!("{hash}  {name}\n")).map_err(on(&sum))?;
    println!("setup {} KB, package {} KB, SHA-256 {hash}", setup.len() / 1024, package.len() / 1024);
    Ok(exe)
}

fn main() {
    match run() {
        Ok(exe) => println!("{}", exe.display()),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
