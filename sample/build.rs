fn main() {
    println!("cargo:rerun-if-env-changed=SAMPLE_VERSION");
    let version = std::env::var("SAMPLE_VERSION").unwrap_or_else(|_| "1.0.0".into());
    println!("cargo:rustc-env=SAMPLE_VERSION={version}");
    slint_build::compile("ui/sample.slint").expect("ui/sample.slint");
}
