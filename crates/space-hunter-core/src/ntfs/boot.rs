//! NTFS boot sector (`$Boot`) parsing.

use super::{NtfsError, u8_at, u16_at, u64_at};

/// Geometry read from sector 0 of an NTFS volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootSector {
    pub bytes_per_sector: u16,
    pub bytes_per_cluster: u32,
    pub mft_lcn: u64,
    pub file_record_size: u32,
}

impl BootSector {
    pub fn parse(sector0: &[u8]) -> Result<Self, NtfsError> {
        if sector0.len() < 0x41 {
            return Err(NtfsError::Truncated);
        }
        if &sector0[3..11] != b"NTFS    " {
            return Err(NtfsError::BadSignature);
        }
        let bytes_per_sector = u16_at(sector0, 0x0B)?;
        if bytes_per_sector == 0 {
            return Err(NtfsError::BadSignature);
        }
        let spc = u8_at(sector0, 0x0D)?;
        let sectors_per_cluster: u32 = match spc {
            0 => return Err(NtfsError::BadSignature),
            1..=0x80 => u32::from(spc),
            // Values above 0x80 encode 2^(256 - v).
            _ => 1u32
                .checked_shl(256 - u32::from(spc))
                .ok_or(NtfsError::BadSignature)?,
        };
        let bytes_per_cluster = u32::from(bytes_per_sector)
            .checked_mul(sectors_per_cluster)
            .ok_or(NtfsError::BadSignature)?;
        let mft_lcn = u64_at(sector0, 0x30)?;
        let cpr = u8_at(sector0, 0x40)? as i8;
        let file_record_size = match cpr {
            0 => return Err(NtfsError::BadSignature),
            // Negative n means 2^(-n) bytes.
            i8::MIN..=-1 => 1u32
                .checked_shl(u32::from(cpr.unsigned_abs()))
                .ok_or(NtfsError::BadSignature)?,
            n => bytes_per_cluster
                .checked_mul(n as u32)
                .ok_or(NtfsError::BadSignature)?,
        };
        Ok(Self {
            bytes_per_sector,
            bytes_per_cluster,
            mft_lcn,
            file_record_size,
        })
    }
}
