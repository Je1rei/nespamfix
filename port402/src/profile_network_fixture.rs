//! Synthetic state for the unit tests and the separately built UI sender.
//! Never linked into the shipped application. All adapter addresses are reserved examples.
use super::*;
const LAB: &str = "0123456789abcdef01234567";
const NIC: &str = "12345678-1000-4010-8511-110020003000";
fn adapter(octet: u8) -> dns::SavedDns {
    let ips = if octet == 0 {
        Vec::new()
    } else {
        vec![format!("192.0.2.{octet}")]
    };
    serde_json::from_value(serde_json::json!({
        "guid":NIC, "alias":"Ethernet · стенд",
        "values":[{"fixed":ips, "properties":[],"profile":false},{"fixed":[],"properties":[],"profile":false}]
    })).unwrap()
}
fn sample(step: u8, stamp: Cursor) -> Point {
    let stored = if step == 0 {
        vec![("t.me", "203.0.113.7")]
    } else {
        vec![("t.me", "203.0.113.8"), ("discord.com", "203.0.113.9")]
    };
    let blocks = serde_json::from_value(serde_json::json!({
        "whole": vec![step;32], "personal":{}, "stock":stored
    }))
    .unwrap();
    Point {
        slot: LAB.into(),
        cursor: stamp,
        active: vec![],
        hosts: Some(blocks),
        dns: vec![adapter(if step == 0 { 0 } else { step + 10 })],
    }
}
pub(super) fn snapshot(root: &Path, stage: u8) -> Res<Point> {
    let mut history = History::open(root, LAB)?;
    if stage > 0 && history.cursor.sequence == 0 {
        let start = sample(0, history.cursor.clone());
        let next = sample(1, history.cursor.clone());
        history.append(
            "hosts",
            digest(&start.hosts.unwrap())?,
            digest(&next.hosts.unwrap())?,
        )?;
        history.append(
            NIC,
            digest(start.dns[0].config())?,
            digest(next.dns[0].config())?,
        )?;
        history.save(root, LAB)?;
    }
    Ok(sample(stage.min(2), history.cursor))
}

#[cfg(test)]
#[test]
fn encrypted_point_tracks_system_only_differences_and_unknown_writers() {
    let root = std::env::temp_dir().join(format!("nf-network-demo-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let before = snapshot(&root, 0).unwrap();
    let changed = snapshot(&root, 1).unwrap();
    let foreign = snapshot(&root, 2).unwrap();
    let h = History::load(&root, LAB).unwrap();
    let actions = compare_inner(&before, &changed, Some(&h));
    assert_eq!(actions.len(), 2);
    assert!(actions[0].hosts() && actions[0].enabled());
    assert!(!actions[1].hosts() && actions[1].enabled());
    assert!(compare_inner(&before, &before, Some(&h)).is_empty());
    assert!(
        compare_inner(&before, &foreign, Some(&h))
            .iter()
            .all(|r| !r.enabled())
    );
    assert!(
        compare_inner(&before, &changed, None)
            .iter()
            .all(|r| !r.enabled())
    );
    let mut stale = changed.clone();
    stale.slot = "000000000000000000000000".to_owned();
    assert!(
        compare_inner(&before, &stale, Some(&h))
            .iter()
            .all(|r| !r.enabled())
    );
    stale.dns.clear();
    assert!(
        compare_inner(&before, &stale, Some(&h))[1]
            .detail
            .contains("недоступен")
    );
    let mut legacy = super::super::snapshot(&root, super::super::defaults(), None).unwrap();
    assert!(legacy.windows.is_none());
    assert!(
        serde_json::to_value(&legacy)
            .unwrap()
            .get("windows")
            .is_none()
    );
    assert!(super::compare(None, Some(&before)).is_empty());
    legacy.windows = Some(before);
    super::super::write(&root, &legacy).unwrap();
    let stored = super::super::load(&root).unwrap();
    assert_eq!(legacy.windows, stored.windows);
    let bytes = std::fs::read(root.join(super::super::BACKUP)).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains(NIC));
    std::fs::remove_file(root.join(super::super::BACKUP)).unwrap();
    std::fs::remove_file(History::path(&root, LAB).unwrap()).unwrap();
    std::fs::remove_dir(root).unwrap()
}
