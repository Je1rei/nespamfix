//! Only the existing Rust-to-Rust commit pipe carries restart intent.
//! It has no executable names, credentials, arguments or VPN controls.
use super::{BUSY, CHANGED, Owners, Res, proxy_for_profile};
use crate::zapret::Choice;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Resume {
    pub zap: bool,
    pub telegram: bool,
    pub socks: u16,
}
impl Resume {
    pub fn command(self, nonce: &str) -> String {
        let flags = u8::from(self.zap) | u8::from(self.telegram) << 1;
        if self == Self::default() {
            format!("COMMIT {nonce}")
        } else {
            format!("COMMIT {nonce} {flags} {}", self.socks)
        }
    }
    pub fn parse(line: &str, nonce: &str, native: bool) -> Option<Self> {
        let plain = format!("COMMIT {nonce}");
        if line == plain {
            return Some(Self::default());
        }
        if !native {
            return None;
        }
        let (flags, port) = line
            .strip_prefix(&plain)?
            .strip_prefix(' ')?
            .split_once(' ')?;
        let flags = flags.parse::<u8>().ok()?;
        let socks = port.parse::<u16>().ok()?;
        if flags > 3 || (socks != 0 && socks < 1024) {
            return None;
        }
        let state = Self {
            zap: flags & 1 != 0,
            telegram: flags & 2 != 0,
            socks,
        };
        (state.command(nonce) == line).then_some(state)
    }
}
impl Owners {
    // Capture at the last possible moment. Services and Classic-owned processes
    // survive GUI exit and are reattached normally. Only private jobs die on exit.
    pub fn client_resume(
        &self,
        conf: &serde_json::Value,
        zap_pid: Option<u32>,
        proxy_pid: Option<u32>,
        socks: Option<u16>,
    ) -> Res<Resume> {
        let mut zap = self.zap.try_lock().map_err(|_| BUSY)?;
        let mut proxy = self.proxy.try_lock().map_err(|_| BUSY)?;
        let choice = zap.state();
        if zap.pid() != zap_pid || proxy.running() != proxy_pid {
            return Err(CHANGED.into());
        }
        let local_z = zap.local_process();
        let local_t = proxy.task.local_process();
        if local_z && choice.as_ref() != Some(&Choice::from(conf)) {
            return Err(
                "Настройки Zapret изменились. Примените выбранную стратегию перед обновлением."
                    .into(),
            );
        }
        if local_t && proxy.last != Some(proxy_for_profile(conf)) {
            return Err("Настройки TgWsProxy изменились. Примените их перед обновлением.".into());
        }
        if socks.is_some_and(|p| p < 1024) {
            return Err(CHANGED.into());
        }
        Ok(Resume {
            zap: local_z,
            telegram: local_t,
            socks: socks.unwrap_or(0),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_authenticated_native_commit_can_resume() {
        for zap in [false, true] {
            for telegram in [false, true] {
                for socks in [0, 52525] {
                    let r = Resume {
                        zap,
                        telegram,
                        socks,
                    };
                    let command = r.command("nonce");
                    assert_eq!(Resume::parse(&command, "nonce", true), Some(r));
                    assert_eq!(
                        Resume::parse(&command, "nonce", false).is_some(),
                        r == Resume::default()
                    );
                    assert!(Resume::parse(&command, "other", true).is_none());
                }
            }
        }
        for s in [
            "COMMIT n 4 0",
            "COMMIT n 3 80",
            "COMMIT n 3 1234 vpn",
            "COMMIT n 3 65536",
            "COMMIT n 3 -1",
        ] {
            assert!(Resume::parse(s, "n", true).is_none());
        }
    }
    #[test]
    fn stale_identity_cannot_start_a_service() {
        let owners = Owners::default();
        let c = serde_json::json!({});
        assert_eq!(
            owners.client_resume(&c, None, None, None).unwrap(),
            Resume::default()
        );
        assert!(owners.client_resume(&c, Some(12), None, None).is_err());
        assert!(owners.client_resume(&c, None, Some(12), None).is_err());
    }
}
