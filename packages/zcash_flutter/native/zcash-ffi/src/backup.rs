//! Keep the database and every SQLite sidecar out of Apple device backups.
use crate::wallet_db::Unavailable;
use core_foundation_sys::{
    base::CFRelease,
    number::kCFBooleanTrue,
    url::{
        kCFURLIsExcludedFromBackupKey, CFURLCreateFromFileSystemRepresentation,
        CFURLSetResourcePropertyForKey,
    },
};
use std::{os::unix::ffi::OsStrExt, path::Path, ptr};

pub(crate) fn exclude_directory(directory: &Path) -> Result<(), Unavailable> {
    let path = directory.as_os_str().as_bytes();
    let length = isize::try_from(path.len()).map_err(|_| Unavailable)?;
    // The URL constructor copies the path. The key and Boolean are shared
    // constants. The URL is the only owned reference.
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(ptr::null(), path.as_ptr(), length, 1);
        if url.is_null() {
            return Err(Unavailable);
        }
        let ok = CFURLSetResourcePropertyForKey(
            url,
            kCFURLIsExcludedFromBackupKey,
            kCFBooleanTrue.cast(),
            ptr::null_mut(),
        );
        CFRelease(url.cast());
        (ok != 0).then_some(()).ok_or(Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_existing_wallet_directories_can_be_excluded() {
        let root = tempfile::tempdir().unwrap();
        let wallet = root.path().join("zcash");
        assert!(exclude_directory(&wallet).is_err());
        fs::create_dir(&wallet).unwrap();
        exclude_directory(&wallet).unwrap();
    }
}
