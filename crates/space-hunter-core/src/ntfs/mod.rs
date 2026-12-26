//! Pure NTFS parsing: boot sector, file records, attributes and runlists.
//!
//! No I/O and no `unsafe`. Every slice access is bounds-checked and reports
//! [`NtfsError::Truncated`] rather than panicking, because a corrupt MFT must
//! never crash the app.

use std::fmt;

mod attrs;
mod boot;
mod record;
mod runlist;

pub use attrs::{
    AttrListEntry, AttrListSource, Attribute, DataAttr, FileName, StandardInfo,
    parse_attribute_list,
};
pub use boot::BootSector;
pub use record::{FileRecord, apply_fixups};
pub(crate) use runlist::clusters_in_use;
pub use runlist::{Run, decode_runlist};

/// Mask a 64-bit file reference down to its 48-bit record number.
pub const fn record_number(file_ref: u64) -> u64 {
    file_ref & 0x0000_FFFF_FFFF_FFFF
}

/// Why a structure could not be parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NtfsError {
    BadSignature,
    BadFixup,
    Truncated,
    BadRunlist,
}

impl fmt::Display for NtfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NtfsError::BadSignature => "bad NTFS signature",
            NtfsError::BadFixup => "update sequence mismatch (torn write)",
            NtfsError::Truncated => "NTFS structure is truncated or out of bounds",
            NtfsError::BadRunlist => "malformed runlist",
        })
    }
}

impl std::error::Error for NtfsError {}

// Bounds-checked little-endian readers shared by the parsers.

pub(crate) fn slice(b: &[u8], off: usize, len: usize) -> Result<&[u8], NtfsError> {
    let end = off.checked_add(len).ok_or(NtfsError::Truncated)?;
    b.get(off..end).ok_or(NtfsError::Truncated)
}

pub(crate) fn u8_at(b: &[u8], off: usize) -> Result<u8, NtfsError> {
    b.get(off).copied().ok_or(NtfsError::Truncated)
}

pub(crate) fn u16_at(b: &[u8], off: usize) -> Result<u16, NtfsError> {
    Ok(u16::from_le_bytes(
        slice(b, off, 2)?
            .try_into()
            .map_err(|_| NtfsError::Truncated)?,
    ))
}

pub(crate) fn u32_at(b: &[u8], off: usize) -> Result<u32, NtfsError> {
    Ok(u32::from_le_bytes(
        slice(b, off, 4)?
            .try_into()
            .map_err(|_| NtfsError::Truncated)?,
    ))
}

pub(crate) fn u64_at(b: &[u8], off: usize) -> Result<u64, NtfsError> {
    Ok(u64::from_le_bytes(
        slice(b, off, 8)?
            .try_into()
            .map_err(|_| NtfsError::Truncated)?,
    ))
}

#[cfg(test)]
pub(crate) mod test_support {
    //! Builders for synthetic file records.

    pub const RECORD_SIZE: usize = 1024;
    pub const USN: u16 = 0x0102;

    fn align8(n: usize) -> usize {
        (n + 7) & !7
    }

    fn utf16le(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    /// Builds a 1 KiB record with the given flags, base record and attributes.
    /// Fixups are written as already applied (sector tails hold real data).
    pub fn build_record(flags: u16, base: u64, attrs: &[Vec<u8>]) -> Vec<u8> {
        let mut r = vec![0u8; RECORD_SIZE];
        r[0..4].copy_from_slice(b"FILE");
        r[4..6].copy_from_slice(&0x30u16.to_le_bytes()); // USA offset
        r[6..8].copy_from_slice(&3u16.to_le_bytes()); // USA count
        r[0x14..0x16].copy_from_slice(&0x38u16.to_le_bytes()); // first attribute
        r[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
        r[0x20..0x28].copy_from_slice(&base.to_le_bytes());
        r[0x30..0x32].copy_from_slice(&USN.to_le_bytes());
        let mut pos = 0x38;
        for a in attrs {
            r[pos..pos + a.len()].copy_from_slice(a);
            pos += a.len();
        }
        r[pos..pos + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        r
    }

    /// Resident attribute with an optional UTF-16 name.
    pub fn resident_attr(ty: u32, name: &str, value: &[u8]) -> Vec<u8> {
        let name_bytes = utf16le(name);
        let name_off = 0x18;
        let value_off = align8(name_off + name_bytes.len());
        let len = align8(value_off + value.len());
        let mut a = vec![0u8; len];
        a[0..4].copy_from_slice(&ty.to_le_bytes());
        a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        a[8] = 0;
        a[9] = (name_bytes.len() / 2) as u8;
        a[0xA..0xC].copy_from_slice(&(name_off as u16).to_le_bytes());
        a[0x10..0x14].copy_from_slice(&(value.len() as u32).to_le_bytes());
        a[0x14..0x16].copy_from_slice(&(value_off as u16).to_le_bytes());
        a[name_off..name_off + name_bytes.len()].copy_from_slice(&name_bytes);
        a[value_off..value_off + value.len()].copy_from_slice(value);
        a
    }

    /// Non-resident attribute. `compressed` is written only when `flags` has
    /// the compressed (0x0001) or sparse (0x8000) bit.
    pub fn non_resident_attr(
        ty: u32,
        name: &str,
        flags: u16,
        allocated: u64,
        real: u64,
        compressed: u64,
        runlist: &[u8],
    ) -> Vec<u8> {
        let name_bytes = utf16le(name);
        let has_comp = flags & 0x8001 != 0;
        let header = if has_comp { 0x48 } else { 0x40 };
        let name_off = header;
        let run_off = align8(name_off + name_bytes.len());
        let len = align8(run_off + runlist.len());
        let mut a = vec![0u8; len];
        a[0..4].copy_from_slice(&ty.to_le_bytes());
        a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        a[8] = 1;
        a[9] = (name_bytes.len() / 2) as u8;
        a[0xA..0xC].copy_from_slice(&(name_off as u16).to_le_bytes());
        a[0xC..0xE].copy_from_slice(&flags.to_le_bytes());
        a[0x20..0x22].copy_from_slice(&(run_off as u16).to_le_bytes());
        a[0x28..0x30].copy_from_slice(&allocated.to_le_bytes());
        a[0x30..0x38].copy_from_slice(&real.to_le_bytes());
        a[0x38..0x40].copy_from_slice(&real.to_le_bytes());
        if has_comp {
            a[0x40..0x48].copy_from_slice(&compressed.to_le_bytes());
        }
        a[name_off..name_off + name_bytes.len()].copy_from_slice(&name_bytes);
        a[run_off..run_off + runlist.len()].copy_from_slice(runlist);
        a
    }

    pub fn std_info_value(modified: i64, file_attributes: u32) -> Vec<u8> {
        let mut v = vec![0u8; 0x30];
        v[0x08..0x10].copy_from_slice(&modified.to_le_bytes());
        v[0x20..0x24].copy_from_slice(&file_attributes.to_le_bytes());
        v
    }

    pub fn file_name_value(parent: u64, namespace: u8, name: &str) -> Vec<u8> {
        let n = utf16le(name);
        let mut v = vec![0u8; 0x42 + n.len()];
        v[0..8].copy_from_slice(&parent.to_le_bytes());
        v[0x40] = (n.len() / 2) as u8;
        v[0x41] = namespace;
        v[0x42..].copy_from_slice(&n);
        v
    }

    /// One attribute-list entry (name-less).
    pub fn attr_list_entry(ty: u32, starting_vcn: u64, file_ref: u64, id: u16) -> Vec<u8> {
        let mut e = vec![0u8; 0x20];
        e[0..4].copy_from_slice(&ty.to_le_bytes());
        e[4..6].copy_from_slice(&0x20u16.to_le_bytes());
        e[7] = 0x1A;
        e[8..16].copy_from_slice(&starting_vcn.to_le_bytes());
        e[0x10..0x18].copy_from_slice(&file_ref.to_le_bytes());
        e[0x18..0x1A].copy_from_slice(&id.to_le_bytes());
        e
    }
}
