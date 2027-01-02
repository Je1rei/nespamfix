//! Capabilities from a release-pinned service descriptor, never a command
//! source. Only modes with an implementation in the client can be enabled.
use serde_json::Value;
pub const DEFAULT_RANGE: &str = "1024-65535";
pub const VIDEO_NAMES: [&str; 5] = ["Выкл.", "Fake", "Disorder", "Disorder 2", "4K"];
const MODES: [&str; 5] = [
    "disabled",
    "ws-fake",
    "ws-disorder",
    "ws-disorder2",
    "nf-fake-4k",
];
pub fn descriptor(script: &[u8]) -> u8 {
    let source = String::from_utf8_lossy(script);
    if !source.contains(":youtube_ws_status") {
        return 0;
    }
    let mut mask = 1u8;
    let mut declared = false;
    let mut native = false;
    for line in source.lines().map(str::trim) {
        if let Some(tail) = line.strip_prefix("call :youtube_ws_mode ") {
            declared = true;
            if let Some(id) = tail
                .split_ascii_whitespace()
                .next()
                .and_then(|name| MODES.iter().position(|k| *k == name))
            {
                mask |= 1 << id;
            }
        }
        if line.starts_with("set \"YoutubeWSProfile=") {
            native = line.contains(
                "--lua-desync=wssize_compensate --in-range=x --lua-desync=wssize:wsize=1:scale=1 ",
            );
        }
    }
    if !declared {
        return 0b11111;
    }
    if mask & 2 != 0 && native {
        mask |= 1 << 4
    }
    if mask == 1 { 0 } else { mask }
}
/// Keep the package's display order. Extract identifiers only, never the
/// two optional server-provided argument strings. An unknown option may be
/// displayed for compatibility, but must not silently select another mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DisplayModes {
    pub ids: Vec<usize>,
    pub unsupported: Vec<String>,
}
pub(crate) fn choices(data: &[u8], mask: u8) -> DisplayModes {
    let source = String::from_utf8_lossy(data);
    let mut list = DisplayModes::default();
    if !source.contains(":youtube_ws_status") {
        return list;
    }
    for line in source.lines().map(str::trim) {
        let Some(tail) = line.strip_prefix("call :youtube_ws_mode ") else {
            continue;
        };
        let Some(name) = tail.split_ascii_whitespace().next() else {
            continue;
        };
        if name.len() > 40
            || !name.as_bytes()[0].is_ascii_lowercase()
            || !name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        {
            continue;
        }
        let mut rest = tail.trim_start()[name.len()..].trim();
        for _ in 0..2 {
            if let Some((_, end)) = rest.strip_prefix('"').and_then(|s| s.split_once('"')) {
                rest = end.trim()
            }
        }
        if !rest.is_empty() {
            continue;
        }
        if let Some(id) = MODES.iter().position(|k| *k == name) {
            if mask & (1 << id) != 0 && !list.ids.contains(&id) {
                list.ids.push(id)
            }
        } else if list.unsupported.len() < 24 && !list.unsupported.iter().any(|k| k == name) {
            list.unsupported.push(name.to_owned())
        }
    }
    if mask & 1 != 0 && !list.ids.contains(&0) {
        list.ids.insert(0, 0)
    }
    for id in 1..MODES.len() {
        if mask & (1 << id) != 0 && !list.ids.contains(&id) {
            list.ids.push(id)
        }
    }
    list
}
pub fn display_modes(v2: bool) -> DisplayModes {
    if !v2 {
        return DisplayModes::default();
    }
    let cat = super::catalog(v2);
    if cat.root.is_some() {
        cat.video_display.clone()
    } else if cat.strategies.is_empty() {
        DisplayModes::default()
    } else {
        DisplayModes {
            ids: (0..MODES.len()).collect(),
            unsupported: vec![],
        }
    }
}
pub fn video(v2: bool) -> u8 {
    if !v2 {
        return 0;
    }
    let cat = super::catalog(v2);
    if cat.strategies.is_empty() {
        return 0;
    }
    if cat.root.is_some() {
        cat.video_mask
    } else {
        0b11111
    }
}
pub fn selected(conf: &Value, v2: bool) -> u8 {
    if !v2 || !conf["youtubeWs"].as_bool().unwrap_or(true) {
        return 0;
    }
    let wanted = conf["youtubeWsMode"]
        .as_u64()
        .filter(|n| (1..=4).contains(n))
        .unwrap_or(2) as u8;
    if video(v2) & (1 << wanted) != 0 {
        wanted
    } else {
        0
    }
}
/// A filter is a list of ports or ordered, inclusive port ranges. Keep the
/// original spelling for interop, but never accept extra options or whitespace.
pub fn interval(text: &str) -> Option<&str> {
    fn port(s: &str) -> Option<u16> {
        if s.len() > 5 || !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<u16>().ok().filter(|n| *n != 0)
    }
    if text.is_empty() || text.len() > 512 {
        return None;
    }
    for group in text.split(',') {
        let (a, b) = group.split_once('-').unwrap_or((group, group));
        if port(a)? > port(b)? {
            return None;
        }
    }
    Some(text)
}
pub fn ranges(c: &Value, v2: bool) -> [String; 2] {
    ["gameTcpPortsV2", "gameUdpPortsV2"].map(|k| {
        if v2 {
            c[k].as_str().and_then(interval).unwrap_or(DEFAULT_RANGE)
        } else {
            DEFAULT_RANGE
        }
        .to_owned()
    })
}
pub fn import_flag(c: &mut Value, v2: bool, raw: &str) -> Result<(), String> {
    let value = |key: &str| {
        raw.lines().find_map(|s| {
            let (k, v) = s.split_once('=')?;
            k.trim().eq_ignore_ascii_case(key).then_some(v.trim())
        })
    };
    let mode = value("mode").unwrap_or_else(|| {
        raw.lines()
            .map(str::trim)
            .find(|s| !s.is_empty() && !s.contains('='))
            .unwrap_or("")
    });
    let id = match mode.to_ascii_lowercase().as_str() {
        "tcp" => 1,
        "udp" => 2,
        "all" => 3,
        "" | "off" | "disabled" => 0,
        _ => return Err("Незнакомый режим игрового фильтра".into()),
    };
    c["gameFilter"] = id.into();
    if v2 {
        for (port, field) in [("tcp", "gameTcpPortsV2"), ("udp", "gameUdpPortsV2")] {
            let range = value(port).unwrap_or(DEFAULT_RANGE);
            c[field] = interval(range)
                .ok_or("Недопустимый диапазон портов в игровом фильтре")?
                .into();
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn supported_video_options() {
        assert_eq!(descriptor(b"call :youtube_ws_mode ws-fake"), 0);
        assert_eq!(descriptor(b":youtube_ws_status\ncall :youtube_ws_mode ws-disorder2\ncall :youtube_ws_mode unsafe"),9);
        let text=b":youtube_ws_status\r\ncall :youtube_ws_mode ws-fake \"untrusted\"\r\nset \"YoutubeWSProfile=--lua-desync=wssize_compensate --in-range=x --lua-desync=wssize:wsize=1:scale=1 --payload=tls_client_hello\"";
        assert_eq!(descriptor(text), 19);
        assert_eq!(
            descriptor(b":youtube_ws_status\ncall :youtube_ws_mode other"),
            0
        );
        assert_eq!(video(false), 0);
    }
    #[test]
    fn service_choices_keep_order_without_forwarding_script_fragments() {
        let catalog=b":youtube_ws_status\ncall :youtube_ws_mode disabled\ncall :youtube_ws_mode ws-disorder2\ncall :youtube_ws_mode ws-fake \"alpha\"\ncall :youtube_ws_mode ws-new \"do not copy\"\ncall :youtube_ws_mode ws-new\ncall :youtube_ws_mode cmd & other\ncall :youtube_ws_mode ../../other";
        let names = choices(catalog, descriptor(catalog));
        assert_eq!(names.ids, [0, 3, 1]);
        assert_eq!(names.unsupported, ["ws-new"]);
    }
    #[test]
    fn range_and_mode_interop() {
        let mut v = json!({"zapretGeneration":2});
        import_flag(
            &mut v,
            true,
            "udp=1024,2050-2090\r\nMoDE = Tcp\r\nTCP = 3000-7000,7100\r\n",
        )
        .unwrap();
        let c = super::super::Choice::from(&v);
        assert_eq!(c.games, 1);
        assert_eq!(c.ports, ["3000-7000,7100", "1024,2050-2090"]);
        assert_eq!(ranges(&v, false), [DEFAULT_RANGE, DEFAULT_RANGE]);
        assert!(interval("1,2-65535").is_some());
        for text in [
            "0",
            "-4",
            "65536",
            "1-0",
            "3-2",
            "-4-7",
            "1,",
            "1,,2",
            "443 --new",
            "443;app",
            "--filter",
            "1200=23",
            "1\n2",
        ] {
            assert!(interval(text).is_none(), "{text}")
        }
        assert!(import_flag(&mut v, true, "mode=udp\nudp=80 --new").is_err());
    }
}
