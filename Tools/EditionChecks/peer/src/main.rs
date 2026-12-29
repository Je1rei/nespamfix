//! Test peer only. No driver, real settings directory or network access.
//! Run as a child of EditionChecks with a synthetic profile in %TEMP%.
use base64::{engine::general_purpose::STANDARD as b64, Engine};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};

fn dpapi(input: &[u8], encrypt: bool) -> Vec<u8> {
    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into().unwrap(),
        pbData: input.as_ptr().cast_mut(),
    };
    let mut dst = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &source,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        } else {
            CryptUnprotectData(
                &source,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        };
        assert_ne!(ok, 0);
        let data = std::slice::from_raw_parts(dst.pbData, dst.cbData as usize).to_vec();
        LocalFree(dst.pbData.cast());
        data
    }
}
fn digest(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}
fn say(line: String) {
    println!("{line}");
    io::stdout().flush().unwrap();
}
fn main() {
    let args: Vec<_> = env::args().collect();
    let dir = PathBuf::from(&args[3]);
    let root = dir.parent().unwrap().parent().unwrap();
    assert!(root
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("EditionChecks-"));
    assert!(root.starts_with(env::temp_dir()));
    let nonce = &args[5];
    let fault = fs::read_to_string(root.join("fault")).unwrap_or_default();
    if fault == "crash" {
        std::process::exit(42);
    }
    let input = fs::read(dir.join("classic.dat")).unwrap();
    let data: Value = serde_json::from_slice(&dpapi(&input, false)).unwrap();
    assert_eq!(data["Protocol"], 1);
    assert_eq!(data["Running"], json!(["zapret", "tgwsproxy"]));
    assert!(data["ClassicVersion"].is_string());
    assert_eq!(data["Id"], args[4]);
    let files = &data["Files"];
    let bytes = |name: &str| b64.decode(files[name].as_str().unwrap()).unwrap();
    let settings: Value = serde_json::from_slice(&bytes("appdata/settings.json")).unwrap();
    let vpn_key = "appdata/Vpn/profiles.dpapi";
    let mut vpn: Value = serde_json::from_slice(&dpapi(&bytes(vpn_key), false)).unwrap();
    assert_eq!(vpn["KillSwitchEnabled"], true);
    assert_eq!(
        vpn["Subscriptions"][0]["Source"],
        "https://subscription.invalid/sample"
    );
    assert_eq!(settings["userValue"], "пример");
    assert_eq!(bytes("mods/lists/тест/домены.txt"), b"example.invalid");
    match args[1].as_str() {
        "--classic-import-v1" | "--classic-run-v1" | "--classic-update-v1" => {
            let hash = if args[1] == "--classic-import-v1" {
                digest(&input)
            } else {
                "-".into()
            };
            if fault == "stale" {
                say("READY old bad".into());
                return;
            }
            say(format!("READY {nonce} {hash}"));
            let mut response = String::new();
            io::stdin().read_line(&mut response).unwrap();
            assert_eq!(response.trim(), format!("COMMIT {nonce}"));
            if fault == "no-ack" {
                return;
            }
            fs::write(
                root.join("action"),
                args.get(7).map(String::as_str).unwrap_or("manual"),
            )
            .unwrap();
            say(format!("ACCEPTED {nonce}"));
            // The test has no GUI. Let the parent close its end of the pipe.
            response.clear();
            io::stdin().read_line(&mut response).unwrap();
        }
        "--classic-export-v1" => {
            vpn["ActiveServer"] = json!("test-server-b");
            vpn["Applications"] = json!(["Codex.exe"]);
            vpn["ApplicationFiles"] = json!({"Codex.exe":"C:\\Test\\Codex.exe"});
            let mut edits = json!({
                "appdata/settings.json": b64.encode(br#"{"uiSoundsVolume":0.65}"#),
                "appdata/Vpn/profiles.dpapi": b64.encode(dpapi(&serde_json::to_vec(&vpn).unwrap(),true)),
                "appdata/dns_catalog.json": b64.encode(b"[]")
            });
            if fault == "traversal" {
                edits["../escape"] = json!("AA==");
            }
            if fault == "bad-vpn" {
                edits[vpn_key] = json!("AA==");
            }
            let out = json!({"Protocol":1,"Id":nonce,"Files":edits,"Removed":[]});
            let payload = dpapi(&serde_json::to_vec(&out).unwrap(), true);
            fs::write(dir.join(format!("return-{nonce}.dat")), &payload).unwrap();
            say(format!("EXPORTED {nonce} {}", digest(&payload)));
        }
        _ => std::process::exit(23),
    }
}
