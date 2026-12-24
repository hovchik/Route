fn main() {
    println!("cargo:rerun-if-changed=app.manifest");
    let manifest = std::env::current_dir().unwrap().join("app.manifest");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
    // The program icon, already compiled so that no resource compiler is needed.
    println!("cargo:rerun-if-changed=skiff.res");
    println!("cargo:rustc-link-arg-bins={}", std::env::current_dir().unwrap().join("skiff.res").display());
    // Load DLLs only from System32, so a planted DLL beside the exe is ignored.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
}
