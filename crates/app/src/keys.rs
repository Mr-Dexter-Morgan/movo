//! Keys of services, kept by Windows (Credential Manager) for this user on this PC and nowhere else. Each is stored with
//! the origin it was given for: for another address it is no key.

use std::sync::{Mutex, MutexGuard};

use summary::{Address, Key, Service};
use windows::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
use windows::Win32::Security::Credentials::{CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredEnumerateW, CredFree, CredReadW, CredWriteW};
use windows::core::{HSTRING, PCWSTR, PWSTR};
use zeroize::{Zeroize, Zeroizing};

/// Windows loses entries written or deleted at the same moment, even of different names: one call at a time.
static ONE: Mutex<()> = Mutex::new(());

fn one() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Windows' limit of one entry, bytes.
const MOST: usize = 2560;

#[derive(Debug, PartialEq, Eq)]
pub enum NotKept {
    TooLong,
    /// Windows' error code
    Windows(i32),
}

impl From<windows::core::Error> for NotKept {
    fn from(e: windows::core::Error) -> NotKept {
        NotKept::Windows(e.code().0)
    }
}

/// The entries `<prefix>/<service>`.
#[derive(Clone, Debug)]
pub struct Keys {
    prefix: String,
}

impl Default for Keys {
    fn default() -> Keys {
        Keys { prefix: "Movo/summary".into() }
    }
}

impl Keys {
    #[cfg(test)]
    pub fn of(prefix: &str) -> Keys {
        Keys { prefix: prefix.into() }
    }

    fn name(&self, s: Service) -> HSTRING {
        format!("{}/{}", self.prefix, s.id()).into()
    }

    /// Stores the key and reads it back.
    pub fn put(&self, s: Service, address: &Address, key: &Key) -> Result<(), NotKept> {
        let mut blob = Zeroizing::new(serde_json::json!({ "origin": address.origin(), "key": key.expose() }).to_string().into_bytes());
        if blob.len() > MOST {
            return Err(NotKept::TooLong);
        }
        let _one = one();
        let (mut target, mut user) = (wide(&self.name(s)), wide(&"Movo".into()));
        let c = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            Comment: PWSTR::null(),
            LastWritten: FILETIME::default(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            AttributeCount: 0,
            Attributes: std::ptr::null_mut(),
            TargetAlias: PWSTR::null(),
            UserName: PWSTR(user.as_mut_ptr()),
        };
        // SAFETY: everything pointed to lives until the call returns
        unsafe { CredWriteW(&c, 0) }?;
        match self.read(s, address) {
            Some(k) if k == *key => Ok(()),
            _ => Err(NotKept::Windows(ERROR_NOT_FOUND.0 as i32)),
        }
    }

    /// The key given for this very origin.
    pub fn get(&self, s: Service, address: &Address) -> Option<Key> {
        let _one = one();
        self.read(s, address)
    }

    fn read(&self, s: Service, address: &Address) -> Option<Key> {
        let mut c: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: on success `c` is one entry of Windows', freed below; its bytes are only read and wiped here
        let blob = unsafe {
            CredReadW(PCWSTR(self.name(s).as_ptr()), CRED_TYPE_GENERIC, None, &mut c).ok()?;
            let mut blob = Zeroizing::new(vec![]);
            if !(*c).CredentialBlob.is_null() {
                let theirs = std::slice::from_raw_parts_mut((*c).CredentialBlob, (*c).CredentialBlobSize as usize);
                blob.extend_from_slice(theirs);
                theirs.zeroize();
            }
            CredFree(c.cast());
            blob
        };
        let mut v: serde_json::Value = serde_json::from_slice(&blob).ok()?;
        let given_for = v["origin"].as_str() == Some(address.origin().as_str());
        let serde_json::Value::String(text) = v["key"].take() else { return None };
        let text = Zeroizing::new(text);
        given_for.then(|| Key::new(&text)).flatten()
    }

    /// Also when there is none.
    pub fn remove(&self, s: Service) -> Result<(), NotKept> {
        let _one = one();
        delete(&self.name(s))
    }

    /// Everything under the prefix; for the uninstaller.
    pub fn remove_all(&self) {
        let _one = one();
        let filter: HSTRING = format!("{}/*", self.prefix).into();
        let (mut n, mut all) = (0, std::ptr::null_mut());
        // SAFETY: on success `all` holds `n` entries of Windows', freed at the end; the names are copied before
        let names: Vec<HSTRING> = unsafe {
            if CredEnumerateW(PCWSTR(filter.as_ptr()), None, &mut n, &mut all).is_err() {
                return;
            }
            let names = std::slice::from_raw_parts(all, n as usize).iter().map(|c| HSTRING::from_wide((**c).TargetName.as_wide())).collect();
            CredFree(all.cast());
            names
        };
        for name in names {
            let _ = delete(&name);
        }
    }
}

fn wide(s: &HSTRING) -> Vec<u16> {
    s.iter().copied().chain([0]).collect()
}

fn delete(name: &HSTRING) -> Result<(), NotKept> {
    // SAFETY: the name lives until the call returns
    match unsafe { CredDeleteW(PCWSTR(name.as_ptr()), CRED_TYPE_GENERIC, None) } {
        Err(e) if e.code() != ERROR_NOT_FOUND.to_hresult() => Err(e.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_kept_for_its_origin_alone_and_goes_without_a_trace() {
        let keys = Keys::of(&format!("Movo-test-{}/a", std::process::id()));
        let other = Keys::of(&format!("Movo-test-{}/b", std::process::id()));
        let a = |s: &str| Address::parse(s).unwrap();
        let (home, path, port, http) = (a("https://a.com"), a("https://a.com/other/v1"), a("https://a.com:8443"), a("http://127.0.0.1:443"));
        let key = Key::new("sk-Marker_\"\\'<b>").unwrap();
        assert_eq!((keys.get(Service::Own, &home), keys.remove(Service::Own)), (None, Ok(())));
        keys.put(Service::Own, &home, &Key::new("old").unwrap()).unwrap();
        keys.put(Service::Own, &home, &key).unwrap();
        keys.put(Service::Claude, &home, &key).unwrap();
        other.put(Service::Own, &home, &key).unwrap();
        assert_eq!([&home, &path, &port, &http].map(|o| keys.get(Service::Own, o)), [Some(key.clone()), Some(key.clone()), None, None]);
        assert_eq!(keys.get(Service::OpenAi, &home), None);
        assert_eq!(keys.put(Service::Own, &home, &Key::new(&"k".repeat(MOST)).unwrap()), Err(NotKept::TooLong));
        assert_eq!(keys.get(Service::Own, &home), Some(key.clone()), "the one before stays");
        keys.remove(Service::Own).unwrap();
        assert_eq!((keys.get(Service::Own, &home), keys.get(Service::Claude, &home)), (None, Some(key.clone())));
        keys.remove_all();
        assert_eq!((keys.get(Service::Claude, &home), other.get(Service::Own, &home)), (None, Some(key)), "only its own prefix");
        other.remove_all();
    }
}
