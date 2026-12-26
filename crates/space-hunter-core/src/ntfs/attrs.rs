//! Attribute parsing: `$STANDARD_INFORMATION`, `$FILE_NAME`, `$DATA` and
//! `$ATTRIBUTE_LIST`.

use super::runlist::{Run, decode_runlist};
use super::{NtfsError, record_number, slice, u8_at, u16_at, u32_at, u64_at};

const TYPE_STANDARD_INFORMATION: u32 = 0x10;
const TYPE_ATTRIBUTE_LIST: u32 = 0x20;
const TYPE_FILE_NAME: u32 = 0x30;
const TYPE_DATA: u32 = 0x80;
const TYPE_REPARSE_POINT: u32 = 0xC0;
const FLAG_COMPRESSED: u16 = 0x0001;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
const FLAG_SPARSE: u16 = 0x8000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attribute<'a> {
    StandardInfo(StandardInfo),
    FileName(FileName<'a>),
    Data(DataAttr),
    AttributeList(AttrListSource<'a>),
    /// Reparse tag of a resident `$REPARSE_POINT`. A non-resident one (rare,
    /// large reparse data) is reported as `Space`.
    ReparsePoint(u32),
    /// Any other attribute with clusters of its own.
    Space {
        attr_type: u32,
        runs: Vec<Run>,
    },
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StandardInfo {
    /// Last-write time as a Windows FILETIME.
    pub modified: i64,
    pub file_attributes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileName<'a> {
    pub parent_record: u64,
    pub namespace: u8,
    /// UTF-16LE bytes of the name.
    pub name: &'a [u8],
    /// The reparse tag NTFS copies into the name (offset 0x3C) when the file
    /// is a reparse point; useful when `$REPARSE_POINT` is non-resident.
    pub reparse_tag: Option<u32>,
}

impl FileName<'_> {
    pub fn name_utf16(&self) -> Vec<u16> {
        self.name
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect()
    }

    /// True for the 8.3 alias namespace, which duplicates a Win32 name.
    pub fn is_dos_only(&self) -> bool {
        self.namespace == 2
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataAttr {
    pub named: bool,
    /// The stream name (UTF-16) of a named stream, e.g. `WofCompressedData`.
    pub name: Option<Vec<u16>>,
    /// Real size (non-resident) or value length (resident).
    pub logical: u64,
    /// Size on disk: compressed size for compressed/sparse streams, the
    /// allocated size otherwise, and 0 for resident data.
    pub allocated: u64,
    pub non_resident: bool,
    pub starting_vcn: u64,
    pub runlist: Option<Vec<Run>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttrListSource<'a> {
    Resident(&'a [u8]),
    NonResident { runs: Vec<Run>, real_size: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttrListEntry {
    pub attr_type: u32,
    pub record: u64,
    pub starting_vcn: u64,
}

/// Parses one complete attribute (header plus body) of `ty`.
pub(crate) fn parse_attribute(ty: u32, attr: &[u8]) -> Result<Attribute<'_>, NtfsError> {
    let non_resident = u8_at(attr, 8)? != 0;
    match ty {
        TYPE_STANDARD_INFORMATION if !non_resident => {
            let v = resident_value(attr)?;
            Ok(Attribute::StandardInfo(StandardInfo {
                modified: u64_at(v, 0x08)? as i64,
                file_attributes: u32_at(v, 0x20)?,
            }))
        }
        TYPE_FILE_NAME if !non_resident => {
            let v = resident_value(attr)?;
            let units = usize::from(u8_at(v, 0x40)?);
            let reparse = u32_at(v, 0x38)? & FILE_ATTRIBUTE_REPARSE_POINT != 0;
            let tag = u32_at(v, 0x3C)?;
            Ok(Attribute::FileName(FileName {
                parent_record: record_number(u64_at(v, 0)?),
                namespace: u8_at(v, 0x41)?,
                name: slice(v, 0x42, units * 2)?,
                reparse_tag: (reparse && tag != 0).then_some(tag),
            }))
        }
        TYPE_DATA => parse_data(attr, non_resident).map(Attribute::Data),
        TYPE_ATTRIBUTE_LIST => {
            if non_resident {
                Ok(Attribute::AttributeList(AttrListSource::NonResident {
                    runs: non_resident_runs(attr)?,
                    real_size: u64_at(attr, 0x30)?,
                }))
            } else {
                Ok(Attribute::AttributeList(AttrListSource::Resident(
                    resident_value(attr)?,
                )))
            }
        }
        TYPE_REPARSE_POINT if !non_resident => {
            Ok(Attribute::ReparsePoint(u32_at(resident_value(attr)?, 0)?))
        }
        // Nothing else depends on these, so a bad one is no damage.
        _ if non_resident => {
            Ok(
                non_resident_runs(attr).map_or(Attribute::Other, |runs| Attribute::Space {
                    attr_type: ty,
                    runs,
                }),
            )
        }
        _ => Ok(Attribute::Other),
    }
}

fn resident_value(attr: &[u8]) -> Result<&[u8], NtfsError> {
    let len = u32_at(attr, 0x10)? as usize;
    let off = usize::from(u16_at(attr, 0x14)?);
    slice(attr, off, len)
}

fn non_resident_runs(attr: &[u8]) -> Result<Vec<Run>, NtfsError> {
    let off = usize::from(u16_at(attr, 0x20)?);
    let bytes = attr.get(off..).ok_or(NtfsError::Truncated)?;
    decode_runlist(bytes)
}

/// The attribute's own name (header bytes 9 and 0x0A), if it has one.
fn attr_name(attr: &[u8]) -> Result<Option<Vec<u16>>, NtfsError> {
    let units = usize::from(u8_at(attr, 9)?);
    if units == 0 {
        return Ok(None);
    }
    let off = usize::from(u16_at(attr, 0x0A)?);
    let bytes = slice(attr, off, units * 2)?;
    Ok(Some(
        bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect(),
    ))
}

fn parse_data(attr: &[u8], non_resident: bool) -> Result<DataAttr, NtfsError> {
    let name = attr_name(attr)?;
    let named = name.is_some();
    if !non_resident {
        let v = resident_value(attr)?;
        return Ok(DataAttr {
            named,
            name,
            logical: v.len() as u64,
            allocated: 0,
            non_resident: false,
            starting_vcn: 0,
            runlist: None,
        });
    }
    let flags = u16_at(attr, 0xC)?;
    let starting_vcn = u64_at(attr, 0x10)?;
    let allocated_size = u64_at(attr, 0x28)?;
    let real_size = u64_at(attr, 0x30)?;
    let allocated = if flags & (FLAG_COMPRESSED | FLAG_SPARSE) != 0 {
        u64_at(attr, 0x40)?
    } else {
        allocated_size
    };
    Ok(DataAttr {
        named,
        name,
        logical: real_size,
        allocated,
        non_resident: true,
        starting_vcn,
        runlist: Some(non_resident_runs(attr)?),
    })
}

/// Parses the entries of an `$ATTRIBUTE_LIST` value.
pub fn parse_attribute_list(bytes: &[u8]) -> Result<Vec<AttrListEntry>, NtfsError> {
    const MIN_ENTRY: usize = 0x1A;
    let mut entries = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() {
        let rest = &bytes[pos..];
        // A short tail or a zero type is padding after the last entry.
        if rest.len() < MIN_ENTRY {
            break;
        }
        let attr_type = u32_at(rest, 0)?;
        if attr_type == 0 {
            break;
        }
        let len = usize::from(u16_at(rest, 4)?);
        if len < MIN_ENTRY || len > rest.len() {
            return Err(NtfsError::Truncated);
        }
        entries.push(AttrListEntry {
            attr_type,
            record: record_number(u64_at(rest, 0x10)?),
            starting_vcn: u64_at(rest, 8)?,
        });
        pos += len;
    }
    Ok(entries)
}
