//! OS credential store for direct SSH logins. Account names are opaque and
//! target-bound. Never pass passwords to a command line, log or config file.
use zeroize::Zeroizing;

pub(super) const SUPPORTED: bool = cfg!(any(target_os = "macos", windows, test));
pub(super) const UNAVAILABLE: &str = "ssh-password-unavailable";
pub(super) const UNSUPPORTED: &str = "ssh-password-unsupported";
pub(super) type Secret = Zeroizing<String>;

#[cfg(test)]
pub(super) use memory::{delete, get, set};
#[cfg(not(test))]
pub(super) use native::{delete, get, set};

#[cfg(target_os = "macos")]
mod native {
    use super::*;
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    const SERVICE: &str = "Keepwork SSH";

    pub(crate) fn set(key: &str, password: &str) -> Result<(), String> {
        set_generic_password(SERVICE, key, password.as_bytes()).map_err(|_| UNAVAILABLE.into())
    }

    pub(crate) fn get(key: &str) -> Option<Secret> {
        let data = Zeroizing::new(get_generic_password(SERVICE, key).ok()?);
        Some(Secret::new(std::str::from_utf8(&data).ok()?.into()))
    }

    pub(crate) fn delete(key: &str) -> Result<(), String> {
        match delete_generic_password(SERVICE, key) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == -25300 => Ok(()), // errSecItemNotFound
            Err(_) => Err(UNAVAILABLE.into()),
        }
    }
}

#[cfg(windows)]
mod native {
    use super::*;
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_MAX_CREDENTIAL_BLOB_SIZE,
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };
    use zeroize::Zeroize;

    fn target(key: &str) -> Vec<u16> {
        format!("Keepwork SSH/{key}")
            .encode_utf16()
            .chain(Some(0))
            .collect()
    }

    pub(crate) fn set(key: &str, password: &str) -> Result<(), String> {
        let mut name = target(key);
        let mut user: Vec<u16> = key.encode_utf16().chain(Some(0)).collect();
        let mut data = Zeroizing::new(password.encode_utf16().collect::<Vec<_>>());
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            UserName: user.as_mut_ptr(),
            CredentialBlobSize: (data.len() * 2) as u32,
            CredentialBlob: data.as_mut_ptr().cast(),
            // Per-user and local to this computer, including for domain users.
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // All pointers refer to buffers alive until the synchronous call returns.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }

    pub(crate) fn get(key: &str) -> Option<Secret> {
        let mut found = std::ptr::null_mut();
        // CredReadW owns the result and nested buffers until CredFree.
        unsafe {
            if CredReadW(target(key).as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
                return None;
            }
            let blob = (*found).CredentialBlob;
            let size = (*found).CredentialBlobSize;
            let result = if !blob.is_null()
                && size > 0
                && size <= CRED_MAX_CREDENTIAL_BLOB_SIZE
                && size % 2 == 0
            {
                let bytes = std::slice::from_raw_parts_mut(blob, size as usize);
                let units = Zeroizing::new(
                    bytes
                        .chunks_exact(2)
                        .map(|b| u16::from_le_bytes([b[0], b[1]]))
                        .collect::<Vec<_>>(),
                );
                bytes.zeroize();
                String::from_utf16(&units).ok().map(Secret::new)
            } else {
                None
            };
            CredFree(found.cast());
            result
        }
    }

    pub(crate) fn delete(key: &str) -> Result<(), String> {
        let name = target(key);
        unsafe {
            if CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) == 0
                && GetLastError() != ERROR_NOT_FOUND
            {
                return Err(UNAVAILABLE.into());
            }
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", windows, test)))]
mod native {
    use super::*;
    pub(crate) fn set(_: &str, _: &str) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
    pub(crate) fn get(_: &str) -> Option<Secret> {
        None
    }
    pub(crate) fn delete(_: &str) -> Result<(), String> {
        Err(UNSUPPORTED.into())
    }
}

#[cfg(test)]
mod memory {
    use super::*;
    use std::{collections::BTreeMap, sync::Mutex};
    static ITEMS: Mutex<BTreeMap<String, Secret>> = Mutex::new(BTreeMap::new());

    pub(crate) fn set(key: &str, password: &str) -> Result<(), String> {
        ITEMS
            .lock()
            .unwrap()
            .insert(key.into(), Secret::new(password.into()));
        Ok(())
    }
    pub(crate) fn get(key: &str) -> Option<Secret> {
        ITEMS.lock().unwrap().get(key).cloned()
    }
    pub(crate) fn delete(key: &str) -> Result<(), String> {
        ITEMS.lock().unwrap().remove(key);
        Ok(())
    }
}

#[cfg(all(test, any(target_os = "macos", windows)))]
#[test]
#[ignore = "uses a disposable, randomly named system credential"]
fn native_credential_roundtrip() {
    let key = format!("fixture-{}", uuid::Uuid::new_v4());
    let value = format!(" 测试 {} ", uuid::Uuid::new_v4());
    assert!(native::get(&key).is_none());
    native::set(&key, &value).unwrap();
    let read = native::get(&key);
    native::delete(&key).unwrap();
    assert!(read.is_some_and(|s| *s == value));
    assert!(native::get(&key).is_none());
    native::delete(&key).unwrap();
}
