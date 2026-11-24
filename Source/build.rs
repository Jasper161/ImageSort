use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/imagesort.ico");
    println!("cargo:rerun-if-changed=assets/imagesort.rc");

    let target = env::var("TARGET").expect("Cargo sets TARGET");
    if !target.ends_with("-windows-msvc") {
        return;
    }

    let resource =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR")).join("imagesort.res");
    let status = find_msvc_tools::find(&target, "rc.exe")
        .expect("Windows SDK resource compiler (rc.exe) is required")
        .current_dir("assets")
        .args(["/nologo", "/fo"])
        .arg(&resource)
        .arg("imagesort.rc")
        .status()
        .expect("Could not run the Windows resource compiler");
    assert!(status.success(), "Could not compile the ImageSort icon");

    println!("cargo:rustc-link-arg-bin=imagesort={}", resource.display());
}
