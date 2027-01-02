//! Historical restores are allowed to reconstruct only the two recognized
//! blocks. Never put unrelated system lines in a profile or portable export.
use super::{
    BEGIN, BROKEN, END, Entries, IO, Res, STOCK_BEGIN, STOCK_END, Stock, assets, fs, merge,
    merge_block, parse, parse_stock, replace, store, system_path,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;
const STALE: &str = "Файл hosts изменился после сравнения. Проверьте копию ещё раз";
const SIZE: usize = 8 * 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedBlock {
    whole: [u8; 32],
    personal: Entries,
    stock: Stock,
}
impl SavedBlock {
    pub fn same_blocks(&self, other: &Self) -> bool {
        self.personal == other.personal && self.stock == other.stock
    }
    pub fn description(&self) -> String {
        format!(
            "Личных доменов {} · записей из списка {}",
            self.personal.len(),
            self.stock.len()
        )
    }
    pub(crate) fn matches_entries(&self, expected: &Entries) -> bool {
        &self.personal == expected
    }
    pub fn owns_differ(&self, other: &Self) -> bool {
        self.personal != other.personal
    }
    fn read(bytes: &[u8]) -> Res<Self> {
        if bytes.len() > SIZE || bytes.contains(&0) {
            return Err(BROKEN.into());
        }
        let mut blocks = [Vec::new(), Vec::new()];
        let mut seen = [false; 2];
        let mut inside: Option<usize> = None;
        for row in bytes
            .strip_prefix(super::BOM)
            .unwrap_or(bytes)
            .split_inclusive(|c| *c == b'\n')
        {
            let trimmed = row.trim_ascii();
            if let Some(i) = [BEGIN, STOCK_BEGIN].iter().position(|v| *v == trimmed) {
                if seen[i] || inside.is_some() {
                    return Err(BROKEN.into());
                }
                seen[i] = true;
                inside = Some(i)
            } else if let Some(i) = [END, STOCK_END].iter().position(|v| *v == trimmed) {
                if inside != Some(i) {
                    return Err(BROKEN.into());
                }
                inside = None;
            } else if let Some(i) = inside {
                if blocks[i].len() + row.len() > 1024 * 1024 {
                    return Err(BROKEN.into());
                }
                blocks[i].extend_from_slice(row);
            }
        }
        if inside.is_some() {
            return Err(BROKEN.into());
        }
        let personal = parse([std::str::from_utf8(&blocks[0])
            .map_err(|_| BROKEN)?
            .to_owned()])?;
        let stock = if blocks[1].is_empty() {
            Vec::new()
        } else {
            parse_stock(&blocks[1])?
        };
        Ok(Self {
            whole: Sha256::digest(bytes).into(),
            personal,
            stock,
        })
    }
}
fn read(file: &Path) -> Res<Vec<u8>> {
    use std::io::Read;
    assets::ordinary(file, false)?;
    let mut bytes = Vec::new();
    fs::File::open(file)
        .map_err(|_| IO)?
        .take(SIZE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| IO)?;
    if bytes.len() > SIZE {
        return Err(BROKEN.into());
    }
    Ok(bytes)
}
pub(super) fn note_change(path: &Path, before: &[u8], after: &[u8]) -> Res<()> {
    if before == after {
        return Ok(());
    }
    if read(path)? != after {
        return Err(STALE.into());
    }
    crate::profile::network::record(
        "hosts",
        &SavedBlock::read(before)?,
        &SavedBlock::read(after)?,
    )
}
pub fn saved_block() -> Res<SavedBlock> {
    SavedBlock::read(&read(&system_path()?)?)
}
fn rebuild(
    bytes: &[u8],
    from: &SavedBlock,
    to: &SavedBlock,
    mods: Option<&Entries>,
) -> Res<Vec<u8>> {
    if &SavedBlock::read(bytes)? != from {
        return Err(STALE.into());
    }
    let mut next = bytes.to_vec();
    if from.owns_differ(to) {
        if mods != Some(&to.personal) {
            return Err("Для возврата hosts сначала восстановите соответствующие моды".into());
        }
        next = merge(&next, &to.personal)?;
    }
    if from.stock != to.stock {
        let text = to
            .stock
            .iter()
            .map(|(name, ip)| format!("{ip} {name}\n"))
            .collect::<String>();
        if !text.is_empty() && parse_stock(text.as_bytes())? != to.stock {
            return Err(BROKEN.into());
        }
        next = merge_block(&next, &to.stock, STOCK_BEGIN, STOCK_END)?;
    }
    if !SavedBlock::read(&next)?.same_blocks(to) {
        return Err(BROKEN.into());
    }
    Ok(next)
}
fn swap_checked(
    file: &Path,
    before: &[u8],
    after: &[u8],
    save: impl FnOnce() -> Res<()>,
) -> Res<()> {
    replace(file, before, after)?;
    if read(file)? != after {
        return Err(STALE.into());
    }
    if let Err(e) = save() {
        return if replace(file, after, before).is_ok() && read(file).is_ok_and(|v| v == before) {
            Err(format!("{e}. Записи hosts возвращены"))
        } else {
            Err("Настройки не сохранены. Проверьте hosts, копия исходного файла сохранена".into())
        };
    }
    Ok(())
}
pub(crate) fn apply_copy(
    from: &SavedBlock,
    to: &SavedBlock,
    names: &[String],
    save: impl FnOnce() -> Res<()>,
) -> Res<String> {
    if crate::updates::isolated_guest() || !crate::tunnel::admin() {
        return Err("Для возврата hosts нужны права администратора".into());
    }
    let checked = if from.owns_differ(to) {
        Some(super::entries(names)?)
    } else {
        None
    };
    apply_archived(from, to, checked.as_ref(), save)
}
pub(crate) fn apply_archived(
    from: &SavedBlock,
    to: &SavedBlock,
    entries: Option<&Entries>,
    save: impl FnOnce() -> Res<()>,
) -> Res<String> {
    if crate::updates::isolated_guest() || !crate::tunnel::admin() {
        return Err("Для возврата hosts нужны права администратора".into());
    }
    let file = system_path()?;
    let before = read(&file)?;
    let next = rebuild(&before, from, to, entries)?;
    if next == before {
        return Err(STALE.into());
    }
    let backup = store::root().join("hosts.before.dat");
    if backup.try_exists().map_err(|_| IO)? {
        assets::ordinary(&backup, false)?
    }
    store::save(&backup, &store::dpapi(&before, true)?)?;
    if store::dpapi(&fs::read(&backup).map_err(|_| IO)?, false)? != before {
        return Err(IO.into());
    }
    swap_checked(&file, &before, &next, save)?;
    let linked = note_change(&file, &before, &next).is_ok();
    let _ = crate::dns::flush();
    Ok(if linked {
        "Записи hosts восстановлены и проверены".into()
    } else {
        "Записи hosts восстановлены, история недоступна".into()
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archived_blocks_keep_unrelated_bytes_and_reject_stale_file() {
        let own = parse(["192.0.2.34 example.org".into()]).unwrap();
        let base = b"\xef\xbb\xbf# user comment\r\n127.0.0.1 localhost\r\n";
        let a = merge(base, &own).unwrap();
        let rows = parse_stock(b"203.0.113.8 t.me\n203.0.113.9 discord.com\n").unwrap();
        let b = merge_block(&a, &rows, STOCK_BEGIN, STOCK_END).unwrap();
        let empty = SavedBlock::read(base).unwrap();
        let saved = SavedBlock::read(&b).unwrap();
        assert_eq!(rebuild(base, &empty, &saved, Some(&own)).unwrap(), b);
        assert!(rebuild(base, &empty, &saved, None).is_err());
        assert_eq!(
            rebuild(&b, &saved, &empty, Some(&Entries::new())).unwrap(),
            base
        );
        let mut foreign = b.clone();
        foreign.extend_from_slice(b"# not our line\n");
        assert!(rebuild(&foreign, &saved, &empty, Some(&Entries::new())).is_err());
        assert!(SavedBlock::read(&[BEGIN, b"\n", STOCK_BEGIN, b"\n"].concat()).is_err());
        let mut untrusted = saved.clone();
        untrusted.stock[0].0 = "other.example".into();
        assert!(rebuild(base, &empty, &untrusted, Some(&own)).is_err());
        assert!(
            !serde_json::to_string(&saved)
                .unwrap()
                .contains("user comment")
        );
        let dir = std::env::temp_dir().join(format!("nf-block-copy-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("sample.txt");
        fs::write(&file, base).unwrap();
        assert!(swap_checked(&file, base, &b, || Err("simulated failure".into())).is_err());
        assert_eq!(fs::read(&file).unwrap(), base);
        fs::write(&file, &foreign).unwrap();
        assert!(swap_checked(&file, base, &b, || Ok(())).is_err());
        assert_eq!(fs::read(&file).unwrap(), foreign);
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
