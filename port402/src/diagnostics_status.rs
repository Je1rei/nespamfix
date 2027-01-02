//! Aggregate the public Telegram endpoints and local application indicators.
//! Status never identifies a user's account or claims an active voice call.
use std::sync::{Arc, Mutex};
pub(crate) const DCS: [[u8; 4]; 5] = [
    [149, 154, 175, 50],
    [149, 154, 167, 51],
    [149, 154, 175, 100],
    [149, 154, 167, 91],
    [91, 108, 56, 130],
];
pub(crate) const PORTS: [u16; 3] = [443, 80, 5222];
pub(crate) const EXTRA: [(&str, &str); 4] = [
    (
        "Discord · события WebSocket",
        "site:https://gateway.discord.gg/?v=10&encoding=json",
    ),
    (
        "Discord · медиа",
        "site:https://media.discordapp.net/stickers/1228092333061443654.png",
    ),
    ("UDP · Cloudflare", "site:stun://stun.cloudflare.com:3478"),
    ("UDP · Google", "site:stun://stun.l.google.com:19302"),
];
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Center {
    pub(crate) ms: [Option<u32>; 3],
}
impl Center {
    pub fn fastest(&self) -> Option<u32> {
        self.ms.iter().flatten().copied().min()
    }
    pub fn ports(&self) -> String {
        let labels: Vec<_> = self
            .ms
            .iter()
            .zip(PORTS)
            .filter_map(|(n, p)| n.map(|_| p.to_string()))
            .collect();
        if labels.is_empty() {
            "нет ответа".to_owned()
        } else {
            labels.join(" · ")
        }
    }
    fn probe(ip: [u8; 4]) -> Self {
        let ms = std::thread::scope(|s| {
            let jobs = PORTS.map(|port| {
                s.spawn(move || {
                    let t = std::time::Instant::now();
                    std::net::TcpStream::connect_timeout(
                        &(ip, port).into(),
                        std::time::Duration::from_secs(4),
                    )
                    .ok()
                    .map(|_| t.elapsed().as_millis().min(60000) as u32)
                })
            });
            jobs.map(|j| j.join().ok().flatten())
        });
        Self { ms }
    }
    pub fn result(&self) -> (String, bool) {
        match self.fastest() {
            None => ("Нет ответа на 443, 80 и 5222".into(), false),
            Some(t) => (format!("TCP {} · {t} мс", self.ports()), true),
        }
    }
}
pub(super) type Centers = Arc<Mutex<[Center; 5]>>;
pub(crate) const CLIENTS: [(&str, &str); 4] = [
    ("Telegram", "TelegramLogoIcon"),
    ("Discord", "DiscordLogoIcon"),
    ("Zapret", "Layers"),
    ("TgWsProxy", "TelegramLogoIcon"),
];
#[derive(Default, Debug)]
pub(crate) struct Overview {
    pub apps: Option<[Option<&'static str>; 4]>,
    pub centers: [Center; 5],
}
fn identify(image: &str) -> Option<(usize, &'static str)> {
    // Do not display arbitrary executable names. Match client variants exactly.
    let pairs: &[&[&str]] = &[
        &[
            "Telegram.exe",
            "AyuGram.exe",
            "AyGram.exe",
            "Kotatogram.exe",
            "64Gram.exe",
            "Unigram.exe",
            "TelegramDesktop.exe",
        ],
        &[
            "Discord.exe",
            "DiscordCanary.exe",
            "DiscordPTB.exe",
            "DiscordDevelopment.exe",
        ],
        &["winws2.exe", "winws.exe"],
        &[
            "TgWsProxy.exe",
            "tg-ws-proxy.exe",
            "tg_ws_proxy.exe",
            "Flowseal.exe",
        ],
    ];
    pairs.iter().enumerate().find_map(|(i, names)| {
        names
            .iter()
            .copied()
            .find(|s| s.eq_ignore_ascii_case(image))
            .map(|name| (i, name))
    })
}
impl Overview {
    pub(super) fn capture(centers: &Centers) -> Self {
        let apps = crate::processes::snapshot().ok().map(|list| {
            let sid = super::session(std::process::id());
            let mut found = [None; 4];
            for item in list {
                if let Some((i, name)) = identify(&item.name)
                    && (i == 2 || sid.is_some() && super::session(item.pid) == sid)
                {
                    found[i] = Some(name)
                }
            }
            found
        });
        Self {
            apps,
            centers: centers.lock().map(|v| *v).unwrap_or_default(),
        }
    }
    pub fn responding(&self) -> usize {
        self.centers
            .iter()
            .filter(|v| v.fastest().is_some())
            .count()
    }
    pub fn using_proxy(&self) -> bool {
        self.apps.is_some_and(|a| a[3].is_some())
    }
}
pub(super) fn platform_probes(centers: &Centers) -> Vec<super::ProbeTask> {
    let mut tasks = Vec::new();
    for (i, ip) in DCS.into_iter().enumerate() {
        let shared = centers.clone();
        tasks.push((
            format!("Telegram · DC {}", i + 1),
            std::thread::Builder::new().spawn(move || {
                let value = Center::probe(ip);
                if let Ok(mut rows) = shared.lock() {
                    rows[i] = value
                }
                value.result()
            }),
        ));
    }
    for (label, key) in EXTRA {
        tasks.push((
            label.to_string(),
            std::thread::Builder::new().spawn(move || {
                let Some(t) = crate::servers::find(key) else {
                    return ("Нет пункта в каталоге".into(), false);
                };
                let row =
                    crate::servers::measure(t, None, &std::sync::atomic::AtomicBool::new(false));
                (
                    if row.detail.contains("мс") {
                        row.detail
                    } else {
                        format!("{} · {} мс", row.detail, row.ms)
                    },
                    row.ok,
                )
            }),
        ))
    }
    tasks
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_programs_and_public_services() {
        assert_eq!(identify("wInWs2.exe"), Some((2, "winws2.exe")));
        assert_eq!(
            identify("Discordcanary.exe"),
            Some((1, "DiscordCanary.exe"))
        );
        assert_eq!(identify("Discord-notes.exe"), None);
        for (_, key) in EXTRA {
            assert!(crate::servers::find(key).is_some())
        }
        assert_eq!(CLIENTS.len(), 4);
    }
    #[test]
    fn partial_center_does_not_invent_voice_status() {
        let mut v = Overview::default();
        assert!(!v.using_proxy() && v.responding() == 0);
        v.apps = Some([None, None, None, Some("TgWsProxy.exe")]);
        v.centers[2] = Center {
            ms: [None, Some(35), Some(17)],
        };
        assert_eq!(v.responding(), 1);
        assert!(v.using_proxy() && v.centers[2].result().1);
        assert_eq!(v.centers[2].ports(), "80 · 5222");
        assert_eq!(v.centers[2].fastest(), Some(17));
    }
}
