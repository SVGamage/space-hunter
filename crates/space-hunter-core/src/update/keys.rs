//! The keys an update must be signed with, one of them (R155, R156).

/// The public halves of the owner's keys, as `ssh-keygen` writes them but
/// without the comment, which may name a person or a PC.
/// The first signs every release, the second is the spare.
pub const KEYS: &[&str] = &[
    "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBAftJWmcPJ2U64gRfoVGBfMDmF7ooxn269wraYYu21b1zsoNM/w1InHSc8Dt9sadamsmTV72YqH+1WDUFDPAdsA=",
    "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBMV6AFwdxMMnR6ovt3TDX3SvC1hCvsRcX6nP/sIRmameH+N3u+WGIz/JZZW6iMz2UdH2z5FgTgGDokrltMUg40Y=",
];

/// What a release needs: one key for daily use and a spare.
pub const KEYS_OF_A_RELEASE: usize = 2;

pub(super) const KIND: &[u8] = b"ecdsa-sha2-nistp256";
const CURVE: &[u8] = b"nistp256";

/// The point of a public key on the curve P-256: X, then Y.
pub type Point = [u8; 64];

/// Reads one line of [`KEYS`]. `None` if it is anything else than one ECDSA
/// key on the curve P-256.
pub fn point(line: &str) -> Option<Point> {
    let mut words = line.split(' ');
    let (kind, data) = (words.next()?, words.next()?);
    if kind.as_bytes() != KIND || words.next().is_some() {
        return None;
    }
    point_of(&base64(data)?)
}

/// The same from the bytes, as they also are in a signature.
pub(super) fn point_of(mut key: &[u8]) -> Option<Point> {
    let kind = field(&mut key)?;
    let curve = field(&mut key)?;
    let point = field(&mut key)?;
    if kind != KIND || curve != CURVE || !key.is_empty() {
        return None;
    }
    // 4 means that both coordinates are there.
    match point.split_first()? {
        (4, both) => both.try_into().ok(),
        _ => None,
    }
}

/// Takes a field off the front: its length in four bytes, then as many bytes.
pub(super) fn field<'a>(from: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (len, rest) = from.split_first_chunk::<4>()?;
    let len = usize::try_from(u32::from_be_bytes(*len)).ok()?;
    if len > rest.len() {
        return None;
    }
    let (field, rest) = rest.split_at(len);
    *from = rest;
    Some(field)
}

/// Reads base64 with its `=` at the end. Exactly one text stands for any
/// bytes; every other one is refused.
pub(super) fn base64(text: &str) -> Option<Vec<u8>> {
    let text = text.as_bytes();
    let padding = text.iter().rev().take_while(|b| **b == b'=').count();
    if text.len() % 4 != 0 || padding > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut have) = (0u32, 0);
    for &b in &text[..text.len() - padding] {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
            bits &= (1 << have) - 1;
        }
    }
    // What is left over has to be zero.
    (bits == 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Made for these tests. Nobody has their private halves.
    const ONE: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBBRpWvKfwJ/GoqG9Y8REbs5TfdzveweaPru11XgA0bwFPbf6UhJ5gMAuDvtKJ0bZsbjm2xFDeiQygXf8QDUh9MM=";
    const TWO: &str = "ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBPM3UOvnGMDpcGt/JXb9A7jEL/6KOe8eohL46VmcD7ScjvRa1Jj0r0nm3B/R/bO3ZHVKRJHM1XfZw41FA+DjNrY=";
    const OTHER_KIND: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIP4qcfcR3AF1VnnkYOmJFTyQ2qY88U9z4RGrLThiW34M";

    #[test]
    fn every_key_can_be_read_and_none_is_there_twice() {
        let mut points: Vec<Point> = KEYS.iter().map(|k| point(k).expect(k)).collect();
        points.sort_unstable();
        points.dedup();
        assert_eq!(points.len(), KEYS.len());
        assert_eq!(KEYS.len(), KEYS_OF_A_RELEASE);
    }

    #[test]
    fn a_key_is_read() {
        let (one, two) = (point(ONE).unwrap(), point(TWO).unwrap());
        assert_eq!((one[0], one[63]), (0x14, 0xc3));
        assert_ne!(one, two);
    }

    #[test]
    fn anything_else_is_no_key() {
        let data = ONE.split(' ').nth(1).unwrap();
        for bad in [
            String::new(),
            OTHER_KIND.into(),
            data.into(),
            // A comment, which would be in every copy of the app.
            format!("{ONE} someone@pc"),
            format!("{ONE} "),
            format!("{ONE}\n"),
            format!("ssh-ed25519 {data}"),
            OTHER_KIND.replace("ssh-ed25519", "ecdsa-sha2-nistp256"),
            ONE.replace("BBBBRp", "BBAxRp"),
            format!("{}AAAA", ONE.trim_end_matches('=')),
        ] {
            assert_eq!(point(&bad), None, "{bad:?}");
        }
        for end in 0..ONE.len() {
            assert_eq!(point(&ONE[..end]), None, "{end}");
        }
    }

    #[test]
    fn base64_has_one_text_for_any_bytes() {
        let good: [(&str, &[u8]); 5] = [
            ("", b""),
            ("Zg==", b"f"),
            ("Zm8=", b"fo"),
            ("Zm9v", b"foo"),
            ("+/+/", &[0xfb, 0xff, 0xbf]),
        ];
        for (text, bytes) in good {
            assert_eq!(base64(text).as_deref(), Some(bytes), "{text}");
        }
        for bad in [
            "Zg", "Zg=", "Zh==", "Zm9=", "Z===", "====", "Zg==Zg==", "Zm 9", "Zm9v\n", "é==",
        ] {
            assert_eq!(base64(bad), None, "{bad:?}");
        }
    }
}
