//! Use Xray's local routing API solely for the guarded application list.
//! It has no authentication. No TCP listener and no shared temporary files.
use crate::routing::Plan;
use serde_json::{Value, json};
use std::{
    hash::{BuildHasher, RandomState},
    os::windows::{ffi::OsStrExt, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    ptr, thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1},
        SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::CreateDirectoryW,
    System::Threading::CREATE_NO_WINDOW,
};
type Res<T> = Result<T, String>;
const PRIVATE: &str = "Не удалось защитить канал обновления маршрутов";
const RULES: &str = "Xray не принял новые маршруты приложений";

pub struct Routes {
    pub dir: PathBuf,
    endpoint: String,
    base: Value,
    assets: PathBuf,
    core: crate::updates::xray::SystemCore,
}
impl Routes {
    pub fn create(
        cfg: &mut Value,
        assets: &std::path::Path,
        core: &crate::updates::xray::SystemCore,
    ) -> Res<Self> {
        let base = std::env::var("ProgramData").map_err(|_| PRIVATE)?;
        if base.as_bytes().get(1..3) != Some(b":\\") || !base.is_ascii() {
            return Err(PRIVATE.into());
        }
        let nonce = RandomState::new().hash_one(std::process::id());
        let dir = PathBuf::from(base).join(format!("NespamRust402-{nonce:016x}"));
        let endpoint = dir.join("route.sock").to_str().ok_or(PRIVATE)?[2..].replace('\\', "/");
        if endpoint.len() >= 108 {
            return Err(PRIVATE.into());
        }
        let name: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            let mut sd = ptr::null_mut();
            // The protected DACL is assigned at creation. Never reuse an
            // existing directory. Children inherit admin and SYSTEM only.
            let descriptor = windows_sys::core::w!("O:BAD:P(A;OICI;FA;;;BA)(A;OICI;FA;;;SY)");
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                &mut sd,
                ptr::null_mut(),
            ) == 0
            {
                return Err(PRIVATE.into());
            }
            let acl = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd,
                bInheritHandle: 0,
            };
            let created = CreateDirectoryW(name.as_ptr(), &acl);
            LocalFree(sd);
            if created == 0 {
                return Err(PRIVATE.into());
            }
        }
        cfg["api"] =
            json!({"tag":"rust402-routes","listen":endpoint,"services":["RoutingService"]});
        Ok(Self {
            dir,
            endpoint,
            base: cfg["routing"].clone(),
            assets: assets.to_owned(),
            core: core.clone(),
        })
    }
    pub fn table(&self, plan: &Plan, children: &[String]) -> Value {
        let mut table = self.base.clone();
        let names = plan.names();
        let original = json!(names);
        let mut all = names;
        all.extend(children.iter().map(|p| p.replace('\\', "/")));
        if let Some(rules) = table["rules"].as_array_mut() {
            for r in rules {
                if r["process"] == original {
                    r["process"] = json!(all)
                }
            }
        }
        table
    }
    pub fn update(&self, plan: &Plan, children: &[String]) -> Res<()> {
        let exe = self.core.exe();
        let mut child = Command::new(&exe)
            .current_dir(&self.dir)
            .env("XRAY_LOCATION_ASSET", &self.assets)
            .args([
                "api",
                "adrules",
                &format!("--server=unix:{}", self.endpoint),
                "--timeout=3",
                "stdin:",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| RULES)?;
        let input = child.stdin.take().ok_or(RULES)?;
        let doc = json!({"routing":self.table(plan,children)});
        let sent = thread::spawn(move || serde_json::to_writer(input, &doc).is_ok());
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            match child.try_wait() {
                Ok(Some(status)) => {
                    return if status.success() && sent.join().unwrap_or(false) {
                        Ok(())
                    } else {
                        Err(RULES.into())
                    };
                }
                Ok(None) => thread::sleep(Duration::from_millis(25)),
                Err(_) => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
        Err(RULES.into())
    }
}
impl Drop for Routes {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.dir.join("route.sock"));
        let _ = std::fs::remove_dir(&self.dir);
    }
}
