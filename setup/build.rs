//! The setup carries the name, version and icon of its app, so Windows' question for
//! administrator rights names the right thing. `pack` gives them; without it this is a dummy.

use std::path::{Path, PathBuf};

/// The largest picture in an icon file; it has to be a PNG.
fn png(ico: &[u8]) -> Option<&[u8]> {
    let count = u16::from_le_bytes([*ico.get(4)?, *ico.get(5)?]) as usize;
    (0..count)
        .filter_map(|i| {
            let e = ico.get(6 + i * 16..22 + i * 16)?;
            let n = |at: usize| u32::from_le_bytes([e[at], e[at + 1], e[at + 2], e[at + 3]]) as usize;
            let picture = ico.get(n(12)..n(12) + n(8))?;
            picture.starts_with(b"\x89PNG").then_some(picture)
        })
        .max_by_key(|p| p.len())
}

fn main() {
    for v in ["KARASU_NAME", "KARASU_VERSION", "KARASU_ICON"] {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let var = |name: &str, or: &str| std::env::var(name).unwrap_or_else(|_| or.to_string());
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let default = here.join("../sample/res/sample.ico");
    let icon = std::env::var_os("KARASU_ICON").map_or(default, PathBuf::from);
    println!("cargo:rerun-if-changed={}", icon.display());
    let ico = std::fs::read(&icon).expect("read the icon");
    std::fs::write(out.join("app.ico"), &ico).expect("write the icon");
    std::fs::write(out.join("app.png"), png(&ico).expect("the icon has no PNG picture")).expect("write the picture");

    let slash = |p: &Path| p.display().to_string().replace('\\', "/");
    let logo = out.join("logo.slint");
    let text = format!("export global Logo {{ out property <image> app: @image-url(\"{}\"); }}\n", slash(&out.join("app.png")));
    std::fs::write(&logo, text).expect("write logo.slint");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_library_paths([("logo".to_string(), logo)].into());
    slint_build::compile_with_config("ui/setup.slint", config).expect("ui/setup.slint");

    let version = var("KARASU_VERSION", "0.0.0");
    let numbers = version.split('-').next().unwrap_or("0.0.0").replace('.', ",");
    let trial = std::env::var_os("CARGO_FEATURE_TRIAL").is_some();
    let level = if trial { "asInvoker" } else { "requireAdministrator" };
    let manifest = std::fs::read_to_string("res/setup.manifest").expect("res/setup.manifest");
    std::fs::write(out.join("setup.manifest"), manifest.replace("LEVEL", level)).expect("write the manifest");
    println!("cargo:rerun-if-changed=res/setup.manifest");
    let name = var("KARASU_NAME", "Karasu");
    assert!(name.bytes().all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b)), "KARASU_NAME");
    let rc = format!(
        r#"#pragma code_page(65001)
1 24 "{manifest}"
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
{{
    BLOCK "StringFileInfo"
    {{
        BLOCK "040904B0"
        {{
            VALUE "FileDescription", "{name} Setup"
            VALUE "ProductName", "{name}"
            VALUE "FileVersion", "{version}"
            VALUE "ProductVersion", "{version}"
            VALUE "LegalCopyright", "AGPL-3.0-only"
        }}
    }}
    BLOCK "VarFileInfo"
    {{
        VALUE "Translation", 0x0409, 1200
    }}
}}
"#,
        manifest = slash(&out.join("setup.manifest")),
        icon = slash(&out.join("app.ico")),
    );
    let file = out.join("setup.rc");
    std::fs::write(&file, rc).expect("write the resources");
    embed_resource::compile(&file, embed_resource::NONE).manifest_required().expect("compile the resources");

    // The DLLs the exe names come from System32 only, not from the folder it was downloaded to.
    // `main` does the same for those that are loaded later.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    // One function of advapi32.dll lives in CRYPTBASE.dll. Windows would look for that one beside
    // the exe before `main`, in spite of the flag. Found in Karasu DPI.
    println!("cargo:rustc-link-arg-bins=/DELAYLOAD:advapi32.dll");
    // Only for the app that is opened at the end. What userenv.dll needs itself is not covered by
    // the flag either, so it is loaded when it is asked for, after `main` has set the folders.
    println!("cargo:rustc-link-arg-bins=/DELAYLOAD:userenv.dll");
    println!("cargo:rustc-link-arg-bins=delayimp.lib");
}
