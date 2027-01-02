use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=data/icon.ico");
    println!("cargo:rerun-if-changed=app.rc");
    let res = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("app.res");
    let status = Command::new("rc.exe")
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg("app.rc")
        .status()
        .expect("Windows SDK rc.exe");
    assert!(status.success());
    println!("cargo:rustc-link-arg-bins={}", res.display());
}
