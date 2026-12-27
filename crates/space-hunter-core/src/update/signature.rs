//! The signature under a notice, in the format of `ssh-keygen -Y sign`:
//! <https://github.com/openssh/openssh-portable/blob/master/PROTOCOL.sshsig>.

use super::keys::{KIND, Point, base64, field, point_of};

pub const BEGIN: &str = "-----BEGIN SSH SIGNATURE-----\n";
pub const END: &str = "-----END SSH SIGNATURE-----\n";

/// What `ssh-keygen` is told the signature is for, so that nothing the owner
/// signs for another purpose counts here.
pub const NAMESPACE: &str = "space-hunter-update";

const MAGIC: &[u8] = b"SSHSIG";
const HASH: &[u8] = b"sha512";

#[derive(Debug, Eq, PartialEq)]
pub struct Signature {
    /// Whose it claims to be.
    pub key: Point,
    /// The numbers r and s, 32 bytes each.
    pub numbers: [u8; 64],
}

/// What was signed, and the lines of the signature between the two marks.
pub fn split(file: &[u8]) -> Option<(&[u8], &str)> {
    let begin = BEGIN.as_bytes();
    let at = file.windows(begin.len()).rposition(|w| w == begin)?;
    // At the start of a line.
    if at == 0 || file[at - 1] != b'\n' {
        return None;
    }
    let lines = std::str::from_utf8(&file[at + begin.len()..]).ok()?;
    Some((&file[..at], lines.strip_suffix(END)?))
}

/// Reads those lines. `None` for anything but a signature by an ECDSA key on
/// the curve P-256, for [`NAMESPACE`].
pub fn parse(lines: &str) -> Option<Signature> {
    let text: String = lines.strip_suffix('\n')?.split('\n').collect();
    let bytes = base64(&text)?;
    let mut rest = bytes.strip_prefix(MAGIC)?.strip_prefix(&[0, 0, 0, 1])?;
    let key = point_of(field(&mut rest)?)?;
    let namespace = field(&mut rest)?;
    let reserved = field(&mut rest)?;
    let hash = field(&mut rest)?;
    let mut signature = field(&mut rest)?;
    let kind = field(&mut signature)?;
    let mut numbers = field(&mut signature)?;
    let (r, s) = (field(&mut numbers)?, field(&mut numbers)?);
    let whole = rest.is_empty() && signature.is_empty() && numbers.is_empty();
    let ours = namespace == NAMESPACE.as_bytes() && reserved.is_empty();
    if !whole || !ours || hash != HASH || kind != KIND {
        return None;
    }
    let mut both = [0; 64];
    both[..32].copy_from_slice(&number(r)?);
    both[32..].copy_from_slice(&number(s)?);
    Some(Signature { key, numbers: both })
}

/// A number of up to 32 bytes. It is written without zeros in front, except
/// for one where the first bit would otherwise look like a minus sign.
fn number(bytes: &[u8]) -> Option<[u8; 32]> {
    let bytes = match bytes {
        [0, rest @ ..] if rest.first().is_some_and(|b| *b >= 0x80) => rest,
        [first, ..] if (1..0x80).contains(first) => bytes,
        _ => return None,
    };
    let mut out = [0; 32];
    out[32usize.checked_sub(bytes.len())?..].copy_from_slice(bytes);
    Some(out)
}

/// The bytes that the key really signed, for a message with this SHA-512.
pub fn signed_bytes(sha512: &[u8; 64]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    for part in [NAMESPACE.as_bytes(), b"", HASH, sha512] {
        out.extend((part.len() as u32).to_be_bytes());
        out.extend(part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_long_numbers_work() {
        let long = [0xff; 32];
        assert_eq!(number(&long), None, "would be negative");
        let mut with_zero = vec![0];
        with_zero.extend(long);
        assert_eq!(number(&with_zero), Some(long));
        let mut one = [0; 32];
        one[31] = 1;
        assert_eq!(number(&[1]), Some(one));
        for bad in [&[][..], &[0], &[0, 1], &[0, 0, 0x80], &[1; 33]] {
            assert_eq!(number(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_last_mark_counts() {
        let file = format!("a\n{BEGIN}b\n{BEGIN}c\n{END}");
        let (signed, lines) = split(file.as_bytes()).unwrap();
        assert_eq!(signed, format!("a\n{BEGIN}b\n").as_bytes());
        assert_eq!(lines, "c\n");
        for bad in [
            String::new(),
            format!("a{BEGIN}c\n{END}"),
            format!("{BEGIN}c\n{END}"),
            format!("a\n{BEGIN}c\n{END}more"),
            format!("a\n{BEGIN}c\n"),
            format!("a\r\n{}", format!("{BEGIN}c\n{END}").replace('\n', "\r\n")),
        ] {
            assert_eq!(split(bad.as_bytes()), None, "{bad:?}");
        }
    }
}
