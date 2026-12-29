//! Access to published results on the Linux Docker DEV bind mount.
//!
//! The launcher grants the WSL operator and the runtime an inheritable ACL.
//! A private 0600/0700 creation mode masks the named users. Do not chmod a
//! pathname or open the group class indiscriminately: an ACL can contain
//! other named users and groups. Restore only the managed ACL, by descriptor.

#[cfg(not(target_os = "linux"))]
pub fn publish(_: &std::fs::File) -> std::io::Result<()> {
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn publish(file: &std::fs::File) -> std::io::Result<()> {
    use std::{fs, io, os::unix::fs::MetadataExt};
    if std::env::var_os("FULLMAG_SESSION_STORAGE_PROFILE").as_deref()
        != Some(std::ffi::OsStr::new("linux-native-v1"))
    {
        return Ok(());
    }
    // /state is the operator-owned bind admitted by linux_native_host.py.
    // Never derive a grantee from a downloaded document or result path.
    let anchor = fs::symlink_metadata("/state")?;
    if !anchor.is_dir() {
        return Err(io::Error::other("Missing Linux session storage anchor"));
    }
    if anchor.uid() == linux::RUNTIME_UID {
        return Ok(());
    }
    linux::admit(file, anchor.uid(), linux::RUNTIME_UID)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{fs::File, io, os::fd::AsRawFd, os::unix::fs::MetadataExt};

    pub(super) const RUNTIME_UID: u32 = 65532;
    const NAME: &std::ffi::CStr = c"system.posix_acl_access";
    const UNDEFINED: u32 = u32::MAX;

    // Linux UAPI POSIX ACL xattr v2, identical to the launcher default.
    // Mode bits select the effective mask; group:: and other:: stay empty.
    pub(super) fn access_acl(operator: u32, owner: u16, mask: u16) -> Vec<u8> {
        let mut bytes = 2_u32.to_le_bytes().to_vec();
        let mut append = |tag: u16, perm: u16, uid: u32| {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(perm.to_le_bytes());
            bytes.extend(uid.to_le_bytes());
        };
        append(1, owner, UNDEFINED);
        append(2, 7, operator.min(RUNTIME_UID));
        append(2, 7, operator.max(RUNTIME_UID));
        append(4, 0, UNDEFINED);
        append(16, mask, UNDEFINED);
        append(32, 0, UNDEFINED);
        bytes
    }

    pub(super) fn trusted(bytes: &[u8], operator: u32, owner: u16) -> bool {
        matches!(owner, 6 | 7)
            && operator != RUNTIME_UID
            && operator != UNDEFINED
            && [0, 5, owner]
                .into_iter()
                .any(|mask| (mask & !owner) == 0 && bytes == access_acl(operator, owner, mask))
    }

    pub(super) fn set_acl(file: &File, acl: &[u8], flags: i32) -> io::Result<()> {
        // SAFETY: the File and both argument buffers live across the syscall.
        let rc = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                NAME.as_ptr(),
                acl.as_ptr().cast(),
                acl.len(),
                flags,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn admit(file: &File, operator: u32, runtime: u32) -> io::Result<()> {
        let meta = file.metadata()?;
        if meta.uid() != runtime || !(meta.is_dir() || meta.is_file() && meta.nlink() == 1) {
            return Err(io::Error::other(
                "Unexpected owner or link in published results",
            ));
        }
        let mode = if meta.is_dir() { 7 } else { 6 };
        let expected = access_acl(operator, mode, mode);
        let mut actual = vec![0_u8; expected.len()];
        // SAFETY: fgetxattr writes at most actual.len() bytes to our live buffer.
        let n = unsafe {
            libc::fgetxattr(
                file.as_raw_fd(),
                NAME.as_ptr(),
                actual.as_mut_ptr().cast(),
                actual.len(),
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        actual.truncate(n as usize);
        if !trusted(&actual, operator, mode) {
            return Err(io::Error::other("Unexpected inherited result ACL"));
        }
        if actual != expected {
            set_acl(file, &expected, libc::XATTR_REPLACE)?;
        }
        Ok(())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::linux::*;
    use std::{fs, os::unix::fs::MetadataExt};

    #[test]
    fn acl_accepts_only_the_operator_and_the_runtime() {
        let expected = access_acl(1000, 7, 0);
        assert_eq!(expected.len(), 52);
        assert_eq!(&expected[0..4], &[2, 0, 0, 0]);
        assert!(trusted(&expected, 1000, 7));
        assert!(!trusted(&expected, 1001, 7));
        assert!(!trusted(&expected, 1000, 6));
        assert!(trusted(&access_acl(70000, 6, 0), 70000, 6));
        assert!(!trusted(&expected[..44], 1000, 7));
        for offset in [0, 12, 16, 24, 30, 46] {
            let mut acl = expected.clone();
            acl[offset] ^= 1;
            assert!(!trusted(&acl, 1000, 7));
        }
    }

    #[test]
    fn inherited_default_acl_stays_private_until_publication() {
        use std::{io::Write, os::fd::AsRawFd};

        let temp = tempfile::tempdir().unwrap();
        let dir = fs::File::open(temp.path()).unwrap();
        let owner = dir.metadata().unwrap().uid();
        let operator = if owner == 1000 { 1001 } else { 1000 };
        let default = access_acl(operator, 7, 7);
        // SAFETY: the directory and ACL buffers outlive this call.
        let rc = unsafe {
            libc::fsetxattr(
                dir.as_raw_fd(),
                c"system.posix_acl_default".as_ptr(),
                default.as_ptr().cast(),
                default.len(),
                0,
            )
        };
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
        let mut pending = tempfile::NamedTempFile::new_in(temp.path()).unwrap();
        pending.write_all(b"finished").unwrap();
        let private = tempfile::NamedTempFile::new_in(temp.path()).unwrap();
        assert_eq!(pending.as_file().metadata().unwrap().mode() & 0o777, 0o600);
        admit(pending.as_file(), operator, owner).unwrap();
        let path = temp.path().join("stage-output.json");
        pending.persist_noclobber(&path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o660);
        assert_eq!(fs::read(&path).unwrap(), b"finished");
        assert_eq!(private.as_file().metadata().unwrap().mode() & 0o777, 0o600);

        use std::os::unix::fs::DirBuilderExt;
        let staging = temp.path().join(".stage");
        let published = temp.path().join("generation");
        fs::DirBuilder::new().mode(0o700).create(&staging).unwrap();
        fs::rename(staging, &published).unwrap();
        let generation = fs::File::open(published).unwrap();
        assert_eq!(generation.metadata().unwrap().mode() & 0o777, 0o700);
        admit(&generation, operator, owner).unwrap();
        assert_eq!(generation.metadata().unwrap().mode() & 0o777, 0o770);
    }

    #[test]
    fn inherited_mask_is_repaired_only_on_private_regular_files_or_directories() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("stage.py");
        let file = fs::File::create(&path).unwrap();
        let owner = file.metadata().unwrap().uid();
        let host = 12345;
        set_acl(&file, &access_acl(host, 6, 0), 0).unwrap();
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
        assert!(admit(&file, host + 1, owner).is_err());
        assert!(admit(&file, host, owner + 1).is_err());
        fs::hard_link(&path, temp.path().join("alias")).unwrap();
        assert!(admit(&file, host, owner).is_err());
        fs::remove_file(temp.path().join("alias")).unwrap();
        admit(&file, host, owner).unwrap();
        admit(&file, host, owner).unwrap();
        assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o660);
        let dir = fs::File::open(temp.path()).unwrap();
        set_acl(&dir, &access_acl(host, 7, 5), 0).unwrap();
        admit(&dir, host, owner).unwrap();
        assert_eq!(dir.metadata().unwrap().mode() & 0o777, 0o770);
    }
}
