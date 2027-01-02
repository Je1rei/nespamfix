//! Presentation only. Never rewrite a subscription, server ID or endpoint.
use std::{collections::HashMap, sync::OnceLock};
#[derive(Debug, PartialEq)]
pub(crate) struct Label {
    pub name: String,
    pub country: Option<&'static str>,
}
fn countries() -> &'static HashMap<String, &'static str> {
    static MAP: OnceLock<HashMap<String, &str>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map = HashMap::new();
        for line in include_str!("../data/names.txt").lines() {
            let mut fields = line.split('|');
            let Some(code) = fields.next() else { continue };
            if code.len() != 2 {
                continue;
            }
            map.insert(code.to_owned(), code);
            for name in fields {
                map.insert(name.to_lowercase(), code);
            }
        }
        for (alias, code) in [("UK", "GB"), ("сша", "US"), ("великобритания", "GB")]
        {
            map.insert(alias.into(), code);
        }
        map
    })
}
fn number(c: char) -> Option<u32> {
    for (first, count) in [
        (0x2460, 20),
        (0x24f5, 10),
        (0x2776, 10),
        (0x2780, 10),
        (0x278a, 10),
    ] {
        let n = c as u32;
        if (first..first + count).contains(&n) {
            return Some(n - first + 1);
        }
    }
    None
}
fn decorated(raw: &str) -> (String, Option<&'static str>) {
    let mut flag = None;
    let mut chars = raw.chars().peekable();
    let mut out = String::new();
    let regional = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
    let letter = |c: char| (b'A' + (c as u32 - 0x1f1e6) as u8) as char;
    while let Some(c) = chars.next() {
        if regional(c) && chars.peek().is_some_and(|&n| regional(n)) {
            let code = format!("{}{}", letter(c), letter(chars.next().unwrap()));
            flag = flag.or_else(|| countries().get(&code).copied());
            out.push(' ');
        } else if let Some(n) = number(c) {
            if out.ends_with(char::is_alphanumeric) {
                out.push(' ');
            }
            out.push_str(&n.to_string());
        } else if matches!(c as u32, 0x1f000..=0x1fbff | 0x200b..=0x200f | 0x202a..=0x202e
            | 0x2066..=0x2069 | 0x20e3 | 0x2300..=0x23ff | 0x2460..=0x24ff | 0x2600..=0x27bf
            | 0xfe0e..=0xfe0f | 0xa9 | 0xae | 0x2139 | 0x2122 | 0xfeff)
        {
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    (out.split_whitespace().collect::<Vec<_>>().join(" "), flag)
}
pub(crate) fn announcement(raw: &str) -> String {
    raw.lines()
        .map(|line| decorated(line).0)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}
pub(crate) fn parse(raw: &str) -> Label {
    let (clean, mut country) = decorated(raw);
    let edge = [' ', '-', '·', '|', ':'];
    let mut title = clean.trim_matches(edge);
    let map = countries();
    if let Some(prefix) = title.get(..2)
        && prefix.bytes().all(|c| c.is_ascii_uppercase())
        && !title[2..].starts_with(char::is_alphanumeric)
        && let Some(&code) = map.get(prefix)
    {
        country = country.or(Some(code));
        title = title[2..].trim_start_matches(edge);
    }
    if country.is_none() {
        let lower = title.to_lowercase();
        let words: Vec<_> = lower
            .split(|c: char| !c.is_alphabetic() && c != '-')
            .filter(|s| !s.is_empty())
            .collect();
        'outer: for i in 0..words.len() {
            for n in (1..=5.min(words.len() - i)).rev() {
                if let Some(&code) = map.get(&words[i..i + n].join(" ")) {
                    country = Some(code);
                    break 'outer;
                }
            }
        }
    }
    let name = if title.is_empty() {
        country.unwrap_or("VPN")
    } else {
        title
    }
    .into();
    Label { name, country }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classic_labels_keep_server_numbers_and_hide_decorations() {
        for (raw, title, iso) in [
            (
                "🇪🇪☀️ Ультра Эстония, Discord ②",
                "Ультра Эстония, Discord 2",
                Some("EE"),
            ),
            ("RU 🔥 АВТО ①", "АВТО 1", Some("RU")),
            ("🇺🇸 США, Gemini ①", "США, Gemini 1", Some("US")),
            ("UK | London ❸", "London 3", Some("GB")),
            ("Ультра Эстония", "Ультра Эстония", Some("EE")),
            ("VPN-01", "VPN-01", None),
            ("AUTO", "AUTO", None),
        ] {
            assert_eq!(
                parse(raw),
                Label {
                    name: title.into(),
                    country: iso
                }
            );
        }
        assert_eq!(
            announcement("🇷🇺🔥 АВТО → выбор\n(① и ③)"),
            "АВТО → выбор\n(1 и 3)"
        );
    }
}
