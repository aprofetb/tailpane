//! Secrets in Windows Credential Manager (generic credentials, per user).
//! Settings files only ever contain the target name.

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn store(target: &str, user: &str, secret: &str) -> anyhow::Result<()> {
        let mut t = wide(target);
        let mut u = wide(user);
        let blob: Vec<u8> = secret.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
        let mut cred: CREDENTIALW = unsafe { std::mem::zeroed() };
        cred.Type = CRED_TYPE_GENERIC;
        cred.TargetName = t.as_mut_ptr();
        cred.UserName = u.as_mut_ptr();
        cred.CredentialBlobSize = blob.len() as u32;
        cred.CredentialBlob = blob.as_ptr() as *mut u8;
        cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok == 0 {
            anyhow::bail!("CredWriteW failed (error {})", unsafe { GetLastError() });
        }
        Ok(())
    }

    pub fn load(target: &str) -> anyhow::Result<Option<String>> {
        let t = wide(target);
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        let ok = unsafe { CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) };
        if ok == 0 {
            let e = unsafe { GetLastError() };
            if e == ERROR_NOT_FOUND {
                return Ok(None);
            }
            anyhow::bail!("CredReadW failed (error {e})");
        }
        let s = unsafe {
            let c = &*p;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
            let units: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            let s = String::from_utf16_lossy(&units);
            CredFree(p as _);
            s
        };
        Ok(Some(s))
    }

    pub fn delete(target: &str) -> anyhow::Result<()> {
        let t = wide(target);
        let ok = unsafe { CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 && unsafe { GetLastError() } != ERROR_NOT_FOUND {
            anyhow::bail!("CredDeleteW failed");
        }
        Ok(())
    }
}

#[cfg(windows)]
pub use imp::{delete, load, store};

#[cfg(not(windows))]
pub fn store(_: &str, _: &str, _: &str) -> anyhow::Result<()> {
    anyhow::bail!("credential storage is only implemented on Windows")
}
#[cfg(not(windows))]
pub fn load(_: &str) -> anyhow::Result<Option<String>> {
    Ok(None)
}
#[cfg(not(windows))]
pub fn delete(_: &str) -> anyhow::Result<()> {
    Ok(())
}

/// Tests: true unless running on a CI machine whose session has no
/// Credential Manager (hosted build agents). Always true on a desktop, so a
/// broken store fails the tests there instead of being skipped.
#[cfg(test)]
pub(crate) fn usable_in_tests() -> bool {
    if std::env::var_os("CI").is_none() {
        return true;
    }
    let target = format!("Tailpane/probe/{}", crate::session::new_id());
    let ok = store(&target, "probe", "x").is_ok();
    let _ = delete(&target);
    if !ok {
        eprintln!("skipped: Windows Credential Manager is not available on this CI machine");
    }
    ok
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn round_trip() {
        if !super::usable_in_tests() {
            return;
        }
        // Runs one at a time with the other tests that use Credential Manager:
        // a write could get lost while this test deleted its own entry.
        crate::with_test_home(|_| {
            let target = format!("Tailpane/test/{}", crate::session::new_id());
            super::store(&target, "me", "pä$$wörd").unwrap();
            assert_eq!(super::load(&target).unwrap().as_deref(), Some("pä$$wörd"));
            super::delete(&target).unwrap();
            assert_eq!(super::load(&target).unwrap(), None);
        });
    }
}
