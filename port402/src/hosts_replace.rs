//! Windows may merge ACEs and change the owner, group and inheritance when
//! ReplaceFileW is used, even with flags=0. Stage a verified same-volume copy
//! and rename it without another security merge. Keep the original file object
//! under a recovery link until the new name has been read back.
use super::{IO, Res, assets};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_NO_TOKEN, ERROR_SUCCESS, GetLastError, SetLastError},
    Security::{
        AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, GROUP_SECURITY_INFORMATION,
        GetFileSecurityW, ImpersonateSelf, IsValidSecurityDescriptor, LookupPrivilegeValueW,
        OWNER_SECURITY_INFORMATION, RevertToSelf, SACL_SECURITY_INFORMATION, SE_PRIVILEGE_ENABLED,
        SE_RESTORE_NAME, SE_SECURITY_NAME, SecurityImpersonation, SetFileSecurityW,
        TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CopyFileW, FILE_ATTRIBUTE_ARCHIVE, FILE_ATTRIBUTE_HIDDEN,
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_SYSTEM,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
        GetFileInformationByHandle, SetFileAttributesW, SetFileTime,
    },
    System::{
        SystemInformation::GetSystemDirectoryW,
        Threading::{GetCurrentThread, OpenThreadToken},
    },
};
const ACCESS: &str = "Не удалось сохранить владельца и права доступа к hosts. Запись отменена.";
const CHANGED: &str = "Файл hosts или его права изменены другой программой. Повторите проверку.";
const UNSUPPORTED: &str = "У hosts нестандартные атрибуты или несколько ссылок. Файл не изменён.";
const RIGHTS: u32 =
    OWNER_SECURITY_INFORMATION | GROUP_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
const MAX: u64 = 8 * 1024 * 1024;

pub(super) fn windows_path() -> Res<PathBuf> {
    let mut buffer = vec![0u16; 32768];
    // SAFETY: this is a writable array of the specified number of wide characters.
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if len == 0 || len >= buffer.len() {
        return Err(IO.into());
    }
    let system = PathBuf::from(std::ffi::OsString::from_wide(&buffer[..len]));
    let drivers = system.join("drivers");
    let etc = drivers.join("etc");
    for folder in [&system, &drivers, &etc] {
        assets::ordinary(folder, true)?;
    }
    Ok(etc.join("hosts"))
}
fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain([0]).collect()
}

// The process token is never changed. Only elevate an already authorized
// thread for the two operations on the file descriptor, never for data writes.
fn with_rights<T>(system: bool, restore: bool, action: impl FnOnce() -> Res<T>) -> Res<T> {
    if !system {
        return action();
    }
    struct Revert;
    impl Drop for Revert {
        fn drop(&mut self) {
            // SAFETY: the guard lives entirely on the impersonating thread.
            if unsafe { RevertToSelf() } == 0 {
                std::process::abort();
            }
        }
    }
    // SAFETY: only the current thread is used. Do not disturb a prior token.
    // The local handle closes before the revert guard, also on early returns.
    unsafe {
        let thread = GetCurrentThread();
        let mut raw = null_mut();
        if OpenThreadToken(thread, TOKEN_QUERY, 1, &mut raw) != 0 {
            drop(OwnedHandle::from_raw_handle(raw));
            return Err(ACCESS.into());
        }
        if GetLastError() != ERROR_NO_TOKEN || ImpersonateSelf(SecurityImpersonation) == 0 {
            return Err(ACCESS.into());
        }
        let _scope = Revert;
        if OpenThreadToken(thread, TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, 1, &mut raw) == 0 {
            return Err(ACCESS.into());
        }
        let token = OwnedHandle::from_raw_handle(raw);
        for privilege in [SE_SECURITY_NAME, SE_RESTORE_NAME]
            .into_iter()
            .take(if restore { 2 } else { 1 })
        {
            let mut change = TOKEN_PRIVILEGES::default();
            change.PrivilegeCount = 1;
            change.Privileges[0].Attributes = SE_PRIVILEGE_ENABLED;
            if LookupPrivilegeValueW(null(), privilege, &mut change.Privileges[0].Luid) == 0 {
                return Err(ACCESS.into());
            }
            SetLastError(ERROR_SUCCESS);
            if AdjustTokenPrivileges(token.as_raw_handle(), 0, &change, 0, null_mut(), null_mut())
                == 0
                || GetLastError() != ERROR_SUCCESS
            {
                return Err(ACCESS.into());
            }
        }
        action()
    }
}

// Use the self-relative descriptor, including the SACL for the actual
// Windows file. The legacy file-security pair preserves the source control
// bits on NTFS; managed SetAccessControl can force AUTO_INHERITED.
#[derive(PartialEq, Eq)]
struct Security {
    bits: u32,
    data: Vec<u32>,
}
impl Security {
    fn read(path: &Path, system: bool) -> Res<Self> {
        let name = wide(path);
        let bits = RIGHTS | if system { SACL_SECURITY_INFORMATION } else { 0 };
        with_rights(system, false, || {
            let mut n = 0u32;
            // SAFETY: probe the length first, then use an aligned initialized
            // buffer with a strict size bound. A concurrent size change fails.
            unsafe {
                GetFileSecurityW(name.as_ptr(), bits, null_mut(), 0, &mut n);
                if !(20..=1024 * 1024).contains(&n) {
                    return Err(ACCESS.into());
                }
                let mut data = vec![0u32; (n as usize).div_ceil(4)];
                let ptr = data.as_mut_ptr().cast();
                let mut used = 0;
                if GetFileSecurityW(name.as_ptr(), bits, ptr, n, &mut used) == 0
                    || n != used
                    || IsValidSecurityDescriptor(ptr) == 0
                {
                    return Err(ACCESS.into());
                }
                Ok(Self { bits, data })
            }
        })
    }
    fn apply_to_stage(&self, path: &Path, system: bool) -> Res<()> {
        if Self::read(path, system)? == *self {
            return Ok(());
        }
        let name = wide(path);
        // Setting an absent SACL as a null SACL changes SE_SACL_PRESENT.
        // Leave it absent instead. The full descriptor is still compared.
        let mut control = 0u16;
        let mut revision = 0u32;
        // SAFETY: this is the validated, aligned descriptor returned by Windows.
        if unsafe {
            windows_sys::Win32::Security::GetSecurityDescriptorControl(
                self.data.as_ptr().cast_mut().cast(),
                &mut control,
                &mut revision,
            )
        } == 0
        {
            return Err(ACCESS.into());
        }
        let bits = if control & windows_sys::Win32::Security::SE_SACL_PRESENT == 0 {
            self.bits & !SACL_SECURITY_INFORMATION
        } else {
            self.bits
        };
        with_rights(system, true, || {
            // SAFETY: valid self-relative descriptor from the verified original.
            // SetFileSecurity receives a pointer to input only. Never change the live ACL.
            if unsafe {
                SetFileSecurityW(name.as_ptr(), bits, self.data.as_ptr().cast_mut().cast())
            } == 0
            {
                return Err(ACCESS.into());
            }
            Ok(())
        })?;
        if Self::read(path, system)? != *self {
            return Err(ACCESS.into());
        }
        Ok(())
    }
}

fn info(file: &File) -> Res<BY_HANDLE_FILE_INFORMATION> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file remains open, i is valid writable storage.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut i) } == 0 {
        return Err(IO.into());
    }
    let supported = FILE_ATTRIBUTE_ARCHIVE
        | FILE_ATTRIBUTE_HIDDEN
        | FILE_ATTRIBUTE_SYSTEM
        | FILE_ATTRIBUTE_NORMAL
        | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
    if i.dwFileAttributes & !supported != 0 {
        return Err(UNSUPPORTED.into());
    }
    Ok(i)
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Id(u32, u32, u32);
impl Id {
    fn of(file: &File) -> Res<Self> {
        let i = info(file)?;
        if i.nFileIndexHigh == 0 && i.nFileIndexLow == 0 {
            return Err(IO.into());
        }
        Ok(Self(
            i.dwVolumeSerialNumber,
            i.nFileIndexHigh,
            i.nFileIndexLow,
        ))
    }
    fn at(path: &Path) -> Res<Self> {
        Self::of(&open(path)?)
    }
}
fn open(path: &Path) -> Res<File> {
    assets::ordinary(path, false)?;
    OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|_| IO.into())
}
fn check(file: &mut File, data: &[u8]) -> Res<()> {
    file.rewind().map_err(|_| IO)?;
    let mut read = Vec::new();
    file.take(MAX + 1).read_to_end(&mut read).map_err(|_| IO)?;
    if read != data {
        return Err(CHANGED.into());
    }
    Ok(())
}
fn rename(src: &Path, target: &Path, expected: Id) -> bool {
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_READ_ATTRIBUTES, FILE_RENAME_INFO, FileRenameInfoEx,
        SetFileInformationByHandle,
    };
    // These are FILE_RENAME_FLAG_REPLACE_IF_EXISTS and
    // FILE_RENAME_FLAG_POSIX_SEMANTICS in WinBase.h. Keep both verified
    // handles open throughout publication instead of introducing a write gap.
    const FLAGS: u32 = 0x1 | 0x2;
    if src.parent() != target.parent() || !target.is_absolute() {
        return false;
    }
    let Ok(source) = OpenOptions::new()
        .access_mode(DELETE | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(src)
    else {
        return false;
    };
    if Id::of(&source) != Ok(expected) {
        return false;
    }
    let name = wide(target);
    if name.len() > 32768 {
        return false;
    }
    let bytes = std::mem::size_of::<FILE_RENAME_INFO>() + 2 * name.len();
    let mut buffer = vec![0usize; bytes.div_ceil(std::mem::size_of::<usize>())];
    let request = buffer.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // SAFETY: usize alignment covers the handle, flexible name storage
    // is included and initialized, RootDirectory is null for a full path.
    // The byte count excludes the terminating wide character.
    unsafe {
        (*request).Anonymous.Flags = FLAGS;
        (*request).FileNameLength = ((name.len() - 1) * 2) as u32;
        let dest = std::ptr::addr_of_mut!((*request).FileName).cast::<u16>();
        std::ptr::copy_nonoverlapping(name.as_ptr(), dest, name.len());
        SetFileInformationByHandle(
            source.as_raw_handle(),
            FileRenameInfoEx,
            request.cast(),
            bytes as u32,
        ) != 0
    }
}
struct Scratch(PathBuf, Id);
impl Scratch {
    fn retain(mut self) {
        self.0.clear();
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() && Id::at(&self.0).is_ok_and(|id| id == self.1) {
            let _ = fs::remove_file(&self.0);
        }
    }
}

pub(super) fn replace(target: &Path, original: &[u8], result: &[u8]) -> Res<()> {
    let system = target == windows_path()?;
    if !system && !cfg!(test) {
        return Err(IO.into());
    }
    transaction(target, original, result, system, || Ok(()), || Ok(()))
}
fn transaction(
    target: &Path,
    original: &[u8],
    result: &[u8],
    system: bool,
    before: impl FnOnce() -> Res<()>,
    after: impl FnOnce() -> Res<()>,
) -> Res<()> {
    if original.len() as u64 > MAX || result.len() as u64 > MAX {
        return Err(IO.into());
    }
    let mut held = open(target)?;
    let old_id = Id::of(&held)?;
    let old = info(&held)?;
    if old.nNumberOfLinks != 1 {
        return Err(UNSUPPORTED.into());
    }
    check(&mut held, original)?;
    let security = Security::read(target, system)?;
    if original == result {
        return Ok(());
    }
    let mut salt = [0u8; 16];
    if !crate::servers::http::random(&mut salt) {
        return Err(IO.into());
    }
    let nonce = u128::from_le_bytes(salt);
    let next = target.with_extension(format!("nfrust-{nonce:032x}.new"));
    let backup = target.with_extension(format!("nfrust-{nonce:032x}.old"));
    let (from, to) = (wide(target), wide(&next));
    // CopyFile also transfers alternate streams. Refuse collisions, never
    // truncate a pre-existing temp name, and verify rights before publishing.
    // SAFETY: terminated names. The destination must be a new file.
    if unsafe { CopyFileW(from.as_ptr(), to.as_ptr(), 1) } == 0 {
        return Err(IO.into());
    }
    let new_id = Id::at(&next)?;
    if new_id == old_id || new_id.0 != old_id.0 {
        return Err(IO.into());
    }
    let _staged = Scratch(next.clone(), new_id);
    {
        let mut staged = OpenOptions::new()
            .write(true)
            .read(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&next)
            .map_err(|_| IO)?;
        if Id::of(&staged)? != new_id || info(&staged)?.nNumberOfLinks != 1 {
            return Err(CHANGED.into());
        }
        check(&mut staged, original)?;
        staged.rewind().map_err(|_| IO)?;
        staged
            .write_all(result)
            .and_then(|_| staged.set_len(result.len() as u64))
            .and_then(|_| staged.sync_all())
            .map_err(|_| IO)?;
        // SAFETY: the original creation time remains in scope.
        if unsafe { SetFileTime(staged.as_raw_handle(), &old.ftCreationTime, null(), null()) } == 0
        {
            return Err(IO.into());
        }
    }
    // SAFETY: to is the same NUL-terminated fresh staging path created above.
    if unsafe { SetFileAttributesW(to.as_ptr(), old.dwFileAttributes) } == 0 {
        return Err(IO.into());
    }
    security.apply_to_stage(&next, system)?;
    let mut staged = open(&next)?;
    if Id::of(&staged)? != new_id || info(&staged)?.dwFileAttributes != old.dwFileAttributes {
        return Err(CHANGED.into());
    }
    check(&mut staged, result)?;
    fs::hard_link(target, &backup).map_err(|_| IO)?;
    if Id::at(&backup)? != old_id {
        return Err(CHANGED.into());
    }
    let reserve = Scratch(backup.clone(), old_id);
    before()?;
    if Id::at(target)? != old_id
        || info(&held)?.nNumberOfLinks != 2
        || info(&held)?.dwFileAttributes != old.dwFileAttributes
        || Security::read(target, system)? != security
        || Id::at(&next)? != new_id
        || info(&staged)?.nNumberOfLinks != 1
        || Security::read(&next, system)? != security
    {
        return Err(CHANGED.into());
    }
    check(&mut held, original)?;
    if !rename(&next, target, new_id) {
        return Err(IO.into());
    }
    let verified = (|| {
        after()?;
        if Id::at(target)? != new_id
            || Security::read(target, system)? != security
            || info(&staged)?.dwFileAttributes != old.dwFileAttributes
        {
            return Err(CHANGED.into());
        }
        check(&mut staged, result)
    })();
    if let Err(e) = verified {
        // Never overwrite an unexpected file or discard our only recovery copy.
        if Id::at(target) == Ok(new_id)
            && Id::at(&backup) == Ok(old_id)
            && Security::read(target, system).is_ok_and(|sd| sd == security)
            && Security::read(&backup, system).is_ok_and(|sd| sd == security)
            && info(&staged).is_ok_and(|meta| {
                meta.nNumberOfLinks == 1 && meta.dwFileAttributes == old.dwFileAttributes
            })
            && info(&held).is_ok_and(|meta| {
                meta.nNumberOfLinks == 1 && meta.dwFileAttributes == old.dwFileAttributes
            })
            && check(&mut staged, result).is_ok()
            && check(&mut held, original).is_ok()
            && rename(&backup, target, old_id)
            && Id::at(target) == Ok(old_id)
        {
            return Err(e);
        }
        reserve.retain();
        return Err(format!(
            "Не удалось подтвердить возврат hosts. Исходный файл сохранён в {}",
            backup.display()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const BEFORE: &[u8] = b"# before\r\n127.0.0.1 localhost\r\n";
    const AFTER: &[u8] = b"# after\r\n127.0.0.1 localhost\r\n127.0.0.1 probe-406.test\r\n";
    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rust-hosts-{}-{name}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let file = dir.join("hosts-test");
        fs::write(&file, BEFORE).unwrap();
        file
    }
    fn finish(file: &Path) {
        let dir = file.parent().unwrap();
        assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
        fs::remove_file(file).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    fn exercise(file: &Path, system: bool) {
        let sd = Security::read(file, system).unwrap();
        let original = Id::at(file).unwrap();
        let attrs = info(&open(file).unwrap()).unwrap().dwFileAttributes;
        for post in [false, true] {
            let failure = || Err("injected".to_string());
            let res = if post {
                transaction(file, BEFORE, AFTER, system, || Ok(()), failure)
            } else {
                transaction(file, BEFORE, AFTER, system, failure, || Ok(()))
            };
            assert_eq!(res.unwrap_err(), "injected");
            assert!(Security::read(file, system).unwrap() == sd);
            assert!(Id::at(file).unwrap() == original);
            assert_eq!(fs::read(file).unwrap(), BEFORE);
        }
        transaction(file, BEFORE, AFTER, system, || Ok(()), || Ok(())).unwrap();
        assert!(Id::at(file).unwrap() != original);
        assert!(Security::read(file, system).unwrap() == sd);
        assert_eq!(fs::read(file).unwrap(), AFTER);
        assert_eq!(info(&open(file).unwrap()).unwrap().dwFileAttributes, attrs);
        transaction(file, AFTER, BEFORE, system, || Ok(()), || Ok(())).unwrap();
        assert!(Security::read(file, system).unwrap() == sd);
        assert_eq!(fs::read(file).unwrap(), BEFORE);
        assert_eq!(info(&open(file).unwrap()).unwrap().dwFileAttributes, attrs);
    }
    #[test]
    fn original_object_survives_write_and_verification_failures() {
        let file = fixture("rollback");
        exercise(&file, false);
        finish(&file);
    }
    #[test]
    fn hard_links_and_stale_previews_are_rejected() {
        let file = fixture("links");
        let link = file.with_extension("alias");
        fs::hard_link(&file, &link).unwrap();
        assert_eq!(replace(&file, BEFORE, AFTER).unwrap_err(), UNSUPPORTED);
        assert_eq!(fs::read(&link).unwrap(), BEFORE);
        fs::remove_file(link).unwrap();
        fs::write(&file, b"another writer").unwrap();
        assert_eq!(replace(&file, BEFORE, AFTER).unwrap_err(), CHANGED);
        assert_eq!(fs::read(&file).unwrap(), b"another writer");
        finish(&file);
    }
    #[test]
    fn concurrent_replacement_before_publication_is_preserved() {
        let file = fixture("changed");
        let alternate = file.with_extension("other");
        fs::write(&alternate, b"# other version").unwrap();
        let res = transaction(
            &file,
            BEFORE,
            AFTER,
            false,
            || {
                assert!(rename(&alternate, &file, Id::at(&alternate).unwrap()));
                Ok(())
            },
            || Ok(()),
        );
        assert_eq!(res.unwrap_err(), CHANGED);
        assert_eq!(fs::read(&file).unwrap(), b"# other version");
        finish(&file);
    }
    #[test]
    fn concurrent_replacement_after_publication_keeps_original_for_recovery() {
        let file = fixture("recovery");
        let other = file.with_extension("other");
        fs::write(&other, b"# another application").unwrap();
        let res = transaction(
            &file,
            BEFORE,
            AFTER,
            false,
            || Ok(()),
            || {
                assert!(rename(&other, &file, Id::at(&other).unwrap()));
                Ok(())
            },
        );
        let error = res.unwrap_err();
        assert_eq!(fs::read(&file).unwrap(), b"# another application");
        let saved = fs::read_dir(file.parent().unwrap())
            .unwrap()
            .flatten()
            .find(|f| f.path().extension().is_some_and(|s| s == "old"))
            .unwrap()
            .path();
        assert!(error.ends_with(&saved.display().to_string()));
        assert_eq!(fs::read(&saved).unwrap(), BEFORE);
        fs::remove_file(saved).unwrap();
        finish(&file);
    }
    #[test]
    fn readonly_hosts_is_not_replaced() {
        let file = fixture("readonly");
        let original = fs::metadata(&file).unwrap().permissions();
        let mut restricted = original.clone();
        restricted.set_readonly(true);
        fs::set_permissions(&file, restricted).unwrap();
        assert_eq!(replace(&file, BEFORE, AFTER).unwrap_err(), UNSUPPORTED);
        assert!(fs::metadata(&file).unwrap().permissions().readonly());
        assert_eq!(fs::read(&file).unwrap(), BEFORE);
        fs::set_permissions(&file, original).unwrap();
        finish(&file);
    }
    #[test]
    #[ignore = "explicit guest-only elevated NTFS file with SYSTEM owner"]
    fn vm_system_file_permissions() {
        assert_eq!(
            std::env::var("COMPUTERNAME").as_deref(),
            Ok("DESKTOP-BEKIN16")
        );
        let exe = std::env::current_exe().unwrap();
        let dir = exe.parent().unwrap();
        assert_eq!(
            dir.parent(),
            Some(Path::new(r"C:\Program Files\NespamfixRust402VpnTest"))
        );
        let id = dir
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .strip_prefix("Rust406Acl")
            .unwrap();
        assert!(id.len() == 14 && id.bytes().all(|c| c.is_ascii_digit()));
        assets::ordinary(dir, true).unwrap();
        // A security-only change between staging and commit is a concurrent
        // edit even if the bytes and file ID stay identical.
        let first = dir.join("inherited.fixture");
        let before = Security::read(&first, true).unwrap();
        let alternative = Security::read(&dir.join("protected.fixture"), true).unwrap();
        assert!(before != alternative);
        let id = Id::at(&first).unwrap();
        let abort = transaction(
            &first,
            BEFORE,
            AFTER,
            true,
            || {
                alternative.apply_to_stage(&first, true)?;
                Ok(())
            },
            || Ok(()),
        );
        assert_eq!(abort.unwrap_err(), CHANGED);
        assert!(Id::at(&first).unwrap() == id);
        assert!(Security::read(&first, true).unwrap() == alternative);
        assert_eq!(fs::read(&first).unwrap(), BEFORE);
        before.apply_to_stage(&first, true).unwrap();
        println!("Concurrent ACL change preserved");
        for leaf in ["inherited.fixture", "protected.fixture"] {
            let path = dir.join(leaf);
            assert_eq!(fs::read(&path).unwrap(), BEFORE);
            exercise(&path, true);
            println!("{leaf}: descriptor, attributes and rollback verified");
        }
    }
}
