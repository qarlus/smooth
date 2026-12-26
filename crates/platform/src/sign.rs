//! Signatures with a key that was made on this computer (ECDSA with P-256 and SHA-256).
use windows::core::Result;
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Security::Cryptography::*;

/// What comes before the numbers: a mark for the kind of key, and how long they are.
const HEAD: usize = 8;

pub struct Key {
    handle: BCRYPT_KEY_HANDLE,
    blob: Vec<u8>,
}
impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptDestroyKey(self.handle);
        }
    }
}
impl Key {
    pub fn new() -> Result<Key> {
        unsafe {
            let mut k = Key { handle: Default::default(), blob: vec![0; HEAD + 96] };
            BCryptGenerateKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, &mut k.handle, 256, 0).ok()?;
            BCryptFinalizeKeyPair(k.handle, 0).ok()?;
            let mut n = 0;
            BCryptExportKey(k.handle, None, BCRYPT_ECCPRIVATE_BLOB, Some(&mut k.blob), &mut n, 0).ok()?;
            Ok(k)
        }
    }
    /// From what `hex` gave.
    pub fn from_hex(s: &str) -> Result<Key> {
        let blob: Vec<u8> = s.as_bytes().chunks(2).filter_map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect();
        if blob.len() != HEAD + 96 {
            return Err(E_INVALIDARG.into());
        }
        let mut k = Key { handle: Default::default(), blob };
        unsafe { BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPRIVATE_BLOB, &mut k.handle, &k.blob, 0).ok()? };
        Ok(k)
    }
    pub fn hex(&self) -> String {
        self.blob.iter().map(|b| format!("{b:02x}")).collect()
    }
    /// Both halves of the part everybody may know.
    pub fn public(&self) -> &[u8; 64] {
        self.blob[HEAD..HEAD + 64].try_into().unwrap()
    }
    pub fn sign(&self, text: &[u8]) -> Result<[u8; 64]> {
        let mut out = [0; 64];
        let mut n = 0;
        unsafe { BCryptSignHash(self.handle, None, &hash(text), Some(&mut out), &mut n, BCRYPT_FLAGS(0)).ok()? };
        Ok(out)
    }
}
pub fn hash(b: &[u8]) -> [u8; 32] {
    let mut sum = [0u8; 32];
    let _ = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, b, &mut sum) };
    sum
}
/// Something that has never been before.
pub fn once() -> String {
    let mut b = [0u8; 16];
    let _ = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    b.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_kept_key_is_the_same_key() {
        let a = Key::new().unwrap();
        let b = Key::from_hex(&a.hex()).unwrap();
        assert_eq!(a.public(), b.public());
        let mut s = b.sign(b"text").unwrap();
        let good = |s: &[u8]| unsafe { BCryptVerifySignature(a.handle, None, &hash(b"text"), s, BCRYPT_FLAGS(0)) }.is_ok();
        assert!(good(&s));
        s[5] ^= 1;
        assert!(!good(&s));
        assert!(Key::from_hex("00").is_err() && Key::from_hex(&"0".repeat(208)).is_err());
        assert_ne!(once(), once());
    }
}
