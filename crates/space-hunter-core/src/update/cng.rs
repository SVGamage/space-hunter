//! Hashes and signatures, as Windows computes them (CNG).

use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::NTSTATUS;
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE,
    BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_HASH_HANDLE, BCRYPT_SHA256_ALG_HANDLE,
    BCRYPT_SHA512_ALG_HANDLE, BCryptCreateHash, BCryptDestroyHash, BCryptDestroyKey,
    BCryptFinishHash, BCryptHashData, BCryptImportKeyPair, BCryptVerifySignature,
};

use super::keys::Point;

struct Hash(BCRYPT_HASH_HANDLE);

impl Hash {
    fn new(algorithm: BCRYPT_ALG_HANDLE) -> io::Result<Self> {
        let mut hash = ptr::null_mut();
        // SAFETY: a pseudo-handle of Windows. Without a buffer of ours,
        // Windows makes one itself.
        ok(unsafe {
            BCryptCreateHash(algorithm, &mut hash, ptr::null_mut(), 0, ptr::null(), 0, 0)
        })?;
        Ok(Hash(hash))
    }

    fn add(&mut self, bytes: &[u8]) -> io::Result<()> {
        for part in bytes.chunks(1 << 30) {
            // SAFETY: `part` is readable for its length.
            ok(unsafe { BCryptHashData(self.0, part.as_ptr(), part.len() as u32, 0) })?;
        }
        Ok(())
    }

    fn finish<const N: usize>(self) -> io::Result<[u8; N]> {
        let mut out = [0; N];
        // SAFETY: `out` is writable for its length, which Windows checks.
        ok(unsafe { BCryptFinishHash(self.0, out.as_mut_ptr(), N as u32, 0) })?;
        Ok(out)
    }
}

impl Drop for Hash {
    fn drop(&mut self) {
        // SAFETY: made in `new`, destroyed once.
        unsafe { BCryptDestroyHash(self.0) };
    }
}

/// SHA-256 of what comes in pieces.
pub struct Sha256(Hash);

impl Sha256 {
    pub fn new() -> io::Result<Self> {
        Hash::new(BCRYPT_SHA256_ALG_HANDLE).map(Sha256)
    }

    pub fn add(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.add(bytes)
    }

    pub fn finish(self) -> io::Result<[u8; 32]> {
        self.0.finish()
    }
}

pub fn sha256(bytes: &[u8]) -> io::Result<[u8; 32]> {
    let mut hash = Sha256::new()?;
    hash.add(bytes)?;
    hash.finish()
}

pub fn sha512(bytes: &[u8]) -> io::Result<[u8; 64]> {
    let mut hash = Hash::new(BCRYPT_SHA512_ALG_HANDLE)?;
    hash.add(bytes)?;
    hash.finish()
}

/// Whether `key` made this ECDSA signature for something with this SHA-256.
/// Any trouble counts as no.
pub fn is_signed(sha256: &[u8; 32], numbers: &[u8; 64], key: &Point) -> bool {
    let mut blob = BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes().to_vec();
    blob.extend(32u32.to_le_bytes());
    blob.extend(key);
    let mut handle = ptr::null_mut();
    // SAFETY: `blob` is a BCRYPT_ECCKEY_BLOB with both coordinates behind it.
    // Windows refuses a point that isn't on the curve.
    let made = unsafe {
        BCryptImportKeyPair(
            BCRYPT_ECDSA_P256_ALG_HANDLE,
            ptr::null_mut(),
            BCRYPT_ECCPUBLIC_BLOB,
            &mut handle,
            blob.as_ptr(),
            blob.len() as u32,
            0,
        )
    };
    if made != 0 {
        return false;
    }
    // SAFETY: `handle` was just made and is destroyed once; both buffers are
    // readable for the lengths given.
    unsafe {
        let status = BCryptVerifySignature(
            handle,
            ptr::null(),
            sha256.as_ptr(),
            32,
            numbers.as_ptr(),
            64,
            0,
        );
        BCryptDestroyKey(handle);
        status == 0
    }
}

fn ok(status: NTSTATUS) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::other(format!("CNG error {status:#x}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn hashes_are_the_known_ones() {
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(hex(&sha256(b"abc").unwrap()), abc);
        let mut pieces = Sha256::new().unwrap();
        for piece in [&b"a"[..], b"", b"bc"] {
            pieces.add(piece).unwrap();
        }
        assert_eq!(hex(&pieces.finish().unwrap()), abc);
        assert!(hex(&sha512(b"abc").unwrap()).starts_with("ddaf35a193617abacc417349ae204131"));
    }

    #[test]
    fn a_point_off_the_curve_signs_nothing() {
        assert!(!is_signed(&[1; 32], &[1; 64], &[1; 64]));
        assert!(!is_signed(&[0; 32], &[0; 64], &[0; 64]));
    }
}
