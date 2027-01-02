use std::{env, path::PathBuf, process::Command};
fn main() {
    // The meter is a fixed-function HTTP client, built from the Go standard
    // library. Bind its exact bytes to this client rather than trusting a
    // neighbouring manifest when launching from an elevated process.
    use sha2::{Digest, Sha256};
    println!("cargo:rerun-if-changed=native/meter/main.go");
    println!("cargo:rerun-if-env-changed=NESPAMFIX_GO");
    let out = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .parent().unwrap().join("target/native402");
    std::fs::create_dir_all(&out).unwrap();
    let meter = out.join("NespamfixMeter.exe");
    let status = Command::new(env::var_os("NESPAMFIX_GO").unwrap_or_else(|| "go.exe".into()))
        .env("CGO_ENABLED", "0").env("GOPROXY", "off").env("GOTOOLCHAIN", "local")
        .args(["build", "-trimpath", "-buildvcs=false", "-ldflags", "-s -w", "-o"])
        .arg(&meter).arg("native/meter/main.go").status().expect("Go SDK for meter");
    assert!(status.success(), "Could not build NespamfixMeter");
    let hash = Sha256::digest(std::fs::read(meter).expect("meter binary"));
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    println!("cargo:rustc-env=NESPAMFIX_METER_SHA256={hex}");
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
