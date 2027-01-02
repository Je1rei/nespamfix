//! Original UI sounds, indexed from the desktop application's resource table.
//! Settings may only select embedded IDs. Never treat a preference as a path.
use crate::assets;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Read,
    sync::{LazyLock, OnceLock, mpsc},
    time::{Duration, Instant},
};

pub const ORDER: [usize; 7] = [5, 1, 0, 2, 4, 3, 6];
pub(crate) const THEMES: [&str; 7] = [
    "UiSoft",
    "UiMinimal",
    "UiGlass",
    "SndIndustrial",
    "SndPiano",
    "SndSine",
    "Kenney",
];
pub const LABELS: [&str; 7] = [
    "UI SFX · Soft",
    "UI SFX · Minimal",
    "UI SFX · Glass",
    "SND · Industrial",
    "SND · Piano",
    "SND · Sine",
    "Kenney",
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sound {
    Hover,
    Click,
    On,
    Off,
    Expand,
    Collapse,
    Error,
    Good,
    PanelOpen,
    PanelClose,
    Disabled,
    Typing,
    Completion,
    PowerOff,
}
pub const ROWS: [(Sound, &str); 14] = [
    (Sound::Hover, "Наведение"),
    (Sound::Click, "Нажатие кнопки"),
    (Sound::On, "Тумблер включён"),
    (Sound::Off, "Тумблер выключен"),
    (Sound::Expand, "Раскрытие списка"),
    (Sound::Collapse, "Сворачивание списка"),
    (Sound::PanelOpen, "Открытие панели"),
    (Sound::PanelClose, "Закрытие панели"),
    (Sound::Disabled, "Нажатие на неактивную\nкнопку"),
    (Sound::Typing, "Ввод текста"),
    (Sound::Error, "Ошибка"),
    (Sound::Good, "Успешное действие"),
    (Sound::Completion, "Окончание проверки"),
    (Sound::PowerOff, "Выключение обхода"),
];
#[derive(Deserialize)]
struct Effect {
    label: String,
    hash: String,
}
#[derive(Deserialize)]
struct Pack {
    presets: [String; 14],
    files: BTreeMap<String, Effect>,
}
static LIB: LazyLock<BTreeMap<String, Pack>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/sound-table.json")).expect("shipped effects")
});
pub fn theme(c: &Value) -> usize {
    c["soundTheme"]
        .as_u64()
        .filter(|v| *v < THEMES.len() as u64)
        .unwrap_or(5) as usize
}
/// Keep a drag local to the slider. A timer may save the rest of the profile
/// while the user is still holding the pointer or switching to another app.
#[derive(Default)]
pub(crate) struct VolumeGesture {
    draft: Option<u8>,
    pub focused: bool,
}
impl VolumeGesture {
    pub fn displayed(&self, conf: &Value) -> u8 {
        self.draft.unwrap_or_else(|| volume(conf))
    }
    pub fn active(&self) -> bool {
        self.draft.is_some()
    }
    pub fn drag(&mut self, level: u8) {
        self.draft = Some(level);
        self.focused = true;
    }
    /// Only a real release in the active window supplies a final level.
    /// Return true exactly once so the caller can save and preview the sound.
    pub fn finish(&mut self, conf: &mut Value, release: Option<u8>) -> bool {
        let drag = self.draft.take();
        if release.is_none() {
            self.focused = false;
        }
        let Some(level) = drag.and(release) else {
            return false;
        };
        conf["soundVolume"] = Value::from(level);
        true
    }
}
pub fn track_volume(offset: f32) -> u8 {
    (offset / 110. * 100.).round().clamp(0., 100.) as u8
}
pub fn volume_step(current: u8, key: &str) -> Option<u8> {
    let delta: i16 = match key {
        "left" | "down" => -5,
        "right" | "up" => 5,
        "pageup" => 10,
        "pagedown" => -10,
        "home" => return Some(0),
        "end" => return Some(100),
        _ => return None,
    };
    Some((current as i16 + delta).clamp(0, 100) as u8)
}
#[cfg(test)]
#[test]
fn volume_interaction() {
    for (x, wanted) in [
        (-50., 0),
        (0., 0),
        (11., 10),
        (55., 50),
        (110., 100),
        (300., 100),
    ] {
        assert_eq!(track_volume(x), wanted);
    }
    for (n, key, v) in [
        (0, "left", 0),
        (4, "down", 0),
        (98, "right", 100),
        (50, "up", 55),
        (50, "pageup", 60),
        (50, "pagedown", 40),
        (70, "home", 0),
        (10, "end", 100),
    ] {
        assert_eq!(volume_step(n, key), Some(v));
    }
    assert_eq!(volume_step(20, "escape"), None);
}
pub fn volume(c: &Value) -> u8 {
    c["soundVolume"].as_u64().unwrap_or(10).min(100) as u8
}
#[cfg(test)]
mod volume_gesture_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn interrupted_drag_never_enters_a_settings_write_or_a_late_release() {
        let mut config = json!({"soundVolume":90, "light":false});
        let mut panel = VolumeGesture::default();
        panel.drag(10);
        assert_eq!(panel.displayed(&config), 10);
        config["light"] = json!(true);
        assert_eq!(volume(&config), 90);
        assert!(!panel.finish(&mut config, None));
        assert_eq!(panel.displayed(&config), 90);
        assert!(!panel.focused);
        assert!(!panel.finish(&mut config, Some(10)));
        assert_eq!(config, json!({"soundVolume":90, "light":true}));
    }

    #[test]
    fn real_release_commits_the_final_coordinate_once_and_keeps_key_focus() {
        for (offset, level) in [(-14., 0), (55., 50), (225., 100)] {
            let mut config = json!({});
            let mut panel = VolumeGesture::default();
            panel.drag(12);
            assert!(panel.finish(&mut config, Some(track_volume(offset))));
            assert_eq!(panel.displayed(&config), level);
            assert!(panel.focused && !panel.active());
            assert!(!panel.finish(&mut config, Some(35)));
            assert_eq!(volume(&config), level);
            assert!(!panel.finish(&mut config, None));
            assert!(!panel.focused);
        }
    }
}
fn selected(c: &Value, e: Sound) -> &str {
    let p = &LIB[THEMES[theme(c)]];
    c["soundChoices"][e as usize]
        .as_str()
        .filter(|s| s.is_empty() || p.files.contains_key(*s))
        .unwrap_or(&p.presets[e as usize])
}
pub fn label(c: &Value, e: Sound) -> &'static str {
    LIB[THEMES[theme(c)]]
        .files
        .get(selected(c, e))
        .map_or("Без звука", |v| &v.label)
}
pub fn next_pack(c: &mut Value, delta: i32) {
    let i = ORDER.iter().position(|v| *v == theme(c)).unwrap_or(0) as i32;
    c["soundTheme"] = Value::from(ORDER[(i + delta).rem_euclid(ORDER.len() as i32) as usize]);
    c["soundChoices"] = Value::Null;
}
pub fn step(c: &mut Value, e: Sound, delta: i32) {
    let p = &LIB[THEMES[theme(c)]];
    let mut ids = vec![""];
    ids.extend(p.files.keys().map(String::as_str));
    let i = ids.iter().position(|v| *v == selected(c, e)).unwrap_or(0) as i32;
    let mut choices = vec![Value::Null; ROWS.len()];
    for (event, _) in ROWS {
        choices[event as usize] = Value::from(selected(c, event))
    }
    choices[e as usize] = Value::from(ids[(i + delta).rem_euclid(ids.len() as i32) as usize]);
    c["soundChoices"] = Value::Array(choices)
}
fn gain(data: &mut [u8], volume: u8, hover: bool) -> Option<()> {
    // All original effects use the same canonical PCM16 header. Bounds are
    // checked before passing the fixed buffer into the legacy Windows API.
    if data.len() < 44
        || &data[..4] != b"RIFF"
        || &data[8..16] != b"WAVEfmt "
        || data[16..20] != 16u32.to_le_bytes()
        || data[20..22] != 1u16.to_le_bytes()
        || data[34..36] != 16u16.to_le_bytes()
        || &data[36..40] != b"data"
        || data.len() % 2 != 0
        || data[4..8] != ((data.len() - 8) as u32).to_le_bytes()
        || data[40..44] != ((data.len() - 44) as u32).to_le_bytes()
    {
        return None;
    }
    let scale = volume.min(100) as f32 * if hover { 0.0045 } else { 0.0075 };
    for word in data[44..].chunks_exact_mut(2) {
        let s = i16::from_le_bytes([word[0], word[1]]);
        word.copy_from_slice(&((s as f32 * scale).round() as i16).to_le_bytes());
    }
    Some(())
}
fn samples(pack: &str, id: &str, volume: u8, hover: bool) -> Option<Vec<u8>> {
    let item = LIB.get(pack)?.files.get(id)?;
    let dir = assets::base().ok()?.join("Sounds");
    assets::ordinary(&dir, true).ok()?;
    let dir = dir.join(pack);
    assets::ordinary(&dir, true).ok()?;
    let path = dir.join(format!("{id}.wav"));
    assets::ordinary(&path, false).ok()?;
    let mut data = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(2 * 1024 * 1024)
        .read_to_end(&mut data)
        .ok()?;
    if Sha256::digest(&data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
        != item.hash
    {
        return None;
    }
    gain(&mut data, volume, hover)?;
    Some(data)
}
struct Request {
    pack: &'static str,
    id: String,
    vol: u8,
    event: Sound,
    at: Instant,
}
fn render(rx: mpsc::Receiver<Request>) {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn PlaySoundW(data: *const u8, module: *mut std::ffi::c_void, flags: u32) -> i32;
    }
    let mut last: Option<(Sound, Instant)> = None;
    while let Ok(mut r) = rx.recv() {
        while let Ok(newer) = rx.try_recv() {
            if newer.event != Sound::Hover {
                r = newer
            }
        }
        if r.at.elapsed() > Duration::from_millis(450) {
            continue;
        }
        if last.is_some_and(|(e, at)| {
            e == r.event
                && at.elapsed()
                    < Duration::from_millis(if matches!(e, Sound::PanelOpen | Sound::PanelClose) {
                        350
                    } else {
                        40
                    })
        }) {
            continue;
        }
        if let Some(data) = samples(r.pack, &r.id, r.vol, r.event == Sound::Hover) {
            last = Some((r.event, Instant::now()));
            // SND_MEMORY | SND_NODEFAULT | SND_SYNC. The buffer must outlive
            // this call. No mixer, device or application volume is changed.
            unsafe {
                PlaySoundW(data.as_ptr(), std::ptr::null_mut(), 0x6);
            }
        }
    }
}
pub fn play(c: &Value, event: Sound, preview: bool) {
    if crate::updates::isolated_guest() {
        return;
    }
    if !preview && c["soundsEnabled"] != true || volume(c) == 0 {
        return;
    }
    let event = if !preview && c["panelsSwoosh"] != true {
        match event {
            Sound::PanelOpen => Sound::Expand,
            Sound::PanelClose => Sound::Collapse,
            e => e,
        }
    } else {
        event
    };
    let id = selected(c, event);
    if id.is_empty() {
        return;
    }
    static PLAYER: OnceLock<mpsc::SyncSender<Request>> = OnceLock::new();
    let tx = PLAYER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel(4);
        let _ = std::thread::Builder::new()
            .name("ui-sounds".into())
            .spawn(move || render(rx));
        tx
    });
    let _ = tx.try_send(Request {
        pack: THEMES[theme(c)],
        id: id.into(),
        vol: volume(c),
        event,
        at: Instant::now(),
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn original_presets_and_safe_choices() {
        let mut c = json!({"soundTheme":999,"soundChoices":["../bad","",null]});
        assert_eq!(theme(&c), 5);
        assert_eq!(volume(&c), 10);
        assert_eq!(label(&c, Sound::Hover), "Касание 5");
        assert_eq!(label(&c, Sound::Click), "Без звука");
        assert!(samples("UiSoft", "../bad", 10, false).is_none());
        for i in ORDER {
            assert_eq!(theme(&c), i);
            let pack = &LIB[THEMES[i]];
            for (event, _) in ROWS {
                let id = selected(&c, event).to_owned();
                assert!(id.is_empty() || pack.files.contains_key(&id));
                step(&mut c, event, -1);
                step(&mut c, event, 1);
                assert_eq!(id, selected(&c, event))
            }
            next_pack(&mut c, 1);
        }
        assert_eq!(theme(&c), 5);
        assert_eq!(label(&c, Sound::Click), "Кнопка");
        assert_eq!(label(&c, Sound::Typing), "Без звука");
        assert_eq!(volume(&json!({"soundVolume":999})), 100);
        assert!(gain(&mut [0; 16], 12, false).is_none());
    }
    #[test]
    #[ignore = "requires original effects in packaged VM fixture, no playback"]
    fn vm_sound_files() {
        let mut total = 0;
        for (pack, p) in LIB.iter() {
            for name in p.files.keys() {
                let Some(data) = samples(pack, name, 0, false) else {
                    panic!("invalid original UI sound {pack}/{name}")
                };
                assert!(data[44..].iter().all(|v| *v == 0));
                total += 1;
            }
        }
        assert_eq!(total, 221);
        println!("{total} original UI effects verified, no audio played");
    }
}
