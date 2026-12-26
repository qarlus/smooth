//! Keys for services, kept by the Credential Manager of Windows and not in a file of ours.
use windows::core::*;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Security::Credentials::*;

fn name(id: &str) -> HSTRING {
    HSTRING::from(format!("Smooth/{id}"))
}
pub fn save(id: &str, secret: &str) -> Result<()> {
    let (mut target, mut user, mut blob) = (name(id).to_vec(), vec![0u16], secret.as_bytes().to_vec());
    target.push(0);
    let c = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        LastWritten: FILETIME::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: PWSTR(user.as_mut_ptr()),
        ..Default::default()
    };
    unsafe { CredWriteW(&c, 0) }
}
pub fn load(id: &str) -> Option<String> {
    unsafe {
        let mut c = std::ptr::null_mut();
        CredReadW(&name(id), CRED_TYPE_GENERIC, None, &mut c).ok()?;
        let (p, n) = ((*c).CredentialBlob, (*c).CredentialBlobSize as usize);
        let s = if p.is_null() { None } else { String::from_utf8(std::slice::from_raw_parts(p, n).to_vec()).ok() };
        CredFree(c as _);
        s.filter(|s| !s.is_empty())
    }
}
pub fn forget(id: &str) {
    unsafe {
        let _ = CredDeleteW(&name(id), CRED_TYPE_GENERIC, None);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_key_comes_back_and_goes() {
        let id = format!("test-{}", std::process::id());
        super::save(&id, "sk-zażółć").unwrap();
        assert_eq!(super::load(&id).as_deref(), Some("sk-zażółć"));
        super::forget(&id);
        assert_eq!(super::load(&id), None);
    }
}
