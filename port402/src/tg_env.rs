//! Build a child-only environment. Never change TEMP in the desktop process.
use std::{io, os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::{
    Globalization::{CSTR_EQUAL, CSTR_LESS_THAN, CompareStringOrdinal},
    System::Environment::{FreeEnvironmentStringsW, GetEnvironmentStringsW},
};

struct Snapshot(*mut u16);

impl Drop for Snapshot {
    fn drop(&mut self) {
        // SAFETY: sole owner of the unmodified block from GetEnvironmentStringsW.
        unsafe {
            FreeEnvironmentStringsW(self.0);
        }
    }
}

fn key(entry: &[u16]) -> &[u16] {
    // The per-drive current directory is encoded as "=C:=C:\...".
    let end = entry
        .iter()
        .enumerate()
        .find(|&(i, &v)| i > 0 && v == b'=' as u16)
        .map_or(entry.len(), |(i, _)| i);
    &entry[..end]
}

fn cmp(a: &[u16], b: &[u16]) -> std::cmp::Ordering {
    // SAFETY: environment entries are nonempty counted UTF-16 strings.
    match unsafe { CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1) }
    {
        CSTR_LESS_THAN => std::cmp::Ordering::Less,
        CSTR_EQUAL => std::cmp::Ordering::Equal,
        _ => std::cmp::Ordering::Greater,
    }
}

fn replace(block: &[u16], temp: &Path) -> Vec<u16> {
    let path: Vec<u16> = temp.as_os_str().encode_wide().collect();
    let overrides = ["TEMP", "TMP", "TMPDIR"].map(|name| {
        name.encode_utf16()
            .chain([b'=' as u16])
            .chain(path.iter().copied())
            .collect::<Vec<_>>()
    });
    let mut entries: Vec<_> = block
        .split(|v| *v == 0)
        .take_while(|entry| !entry.is_empty())
        .filter(|entry| !overrides.iter().any(|r| cmp(key(entry), key(r)).is_eq()))
        .chain(overrides.iter().map(Vec::as_slice))
        .collect();
    entries.sort_by(|a, b| cmp(key(a), key(b)));
    entries
        .into_iter()
        .flat_map(|entry| entry.iter().copied().chain([0]))
        .chain([0])
        .collect()
}

pub(super) fn environment(temp: &Path) -> io::Result<Vec<u16>> {
    // SAFETY: the OS returns a stable, double-NUL-terminated snapshot.
    let p = unsafe { GetEnvironmentStringsW() };
    if p.is_null() {
        return Err(io::Error::last_os_error());
    }
    let snapshot = Snapshot(p);
    let mut len = 0;
    // SAFETY: the allocation stays owned by snapshot through replace().
    unsafe {
        while *p.add(len) != 0 || *p.add(len + 1) != 0 {
            len += 1;
        }
        Ok(replace(
            std::slice::from_raw_parts(snapshot.0, len + 2),
            temp,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_child_temp_changes_even_with_drive_entries_and_unpaired_surrogates() {
        let temp = Path::new(r"C:\Мой каталог\сеанс");
        let mut block: Vec<_> =
            "=C:=C:\\src\0PATH=abc=def\0tmp=old\0TeMP=old\0TEMP=old2\0TMPDIR=old\0X="
                .encode_utf16()
                .collect();
        block.extend([0xd800, 0, 0]);
        let mut expected: Vec<_> = "=C:=C:\\src\0PATH=abc=def\0TEMP=C:\\Мой каталог\\сеанс\0TMP=C:\\Мой каталог\\сеанс\0TMPDIR=C:\\Мой каталог\\сеанс\0X=".encode_utf16().collect();
        expected.extend([0xd800, 0, 0]);
        assert_eq!(replace(&block, temp), expected);
        let before = std::env::temp_dir();
        let actual = environment(temp).unwrap();
        assert_eq!(std::env::temp_dir(), before);
        assert!(actual.ends_with(&[0, 0]));
        assert_eq!(
            actual
                .split(|x| *x == 0)
                .filter(|s| *s
                    == "TEMP=C:\\Мой каталог\\сеанс"
                        .encode_utf16()
                        .collect::<Vec<_>>())
                .count(),
            1
        );
    }
}
