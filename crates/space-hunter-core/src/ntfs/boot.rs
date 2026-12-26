//! NTFS boot sector (`$Boot`) parsing.

use super::{NtfsError, u8_at, u16_at, u64_at};

/// Geometry read from sector 0 of an NTFS volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootSector {
    pub bytes_per_sector: u16,
    pub bytes_per_cluster: u32,
    pub mft_lcn: u64,
    pub file_record_size: u32,
    /// Without the copy of this sector at the very end.
    pub total_sectors: u64,
}

impl BootSector {
    /// How many clusters the Volume has.
    pub fn total_clusters(&self) -> u64 {
        let per_cluster = self.bytes_per_cluster / u32::from(self.bytes_per_sector.max(1));
        self.total_sectors / u64::from(per_cluster.max(1))
    }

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
        let total_sectors = u64_at(sector0, 0x28)?;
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
            total_sectors,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sector() -> Vec<u8> {
        let mut s = vec![0u8; 512];
        s[3..11].copy_from_slice(b"NTFS    ");
        s[0x0B..0x0D].copy_from_slice(&512u16.to_le_bytes());
        s[0x0D] = 8;
        s[0x28..0x30].copy_from_slice(&8_000_007u64.to_le_bytes());
        s[0x30..0x38].copy_from_slice(&786_432u64.to_le_bytes());
        s[0x40] = 0xF6;
        s
    }

    #[test]
    fn boot_sector_parses() {
        let b = BootSector::parse(&sector()).unwrap();
        assert_eq!(b.bytes_per_sector, 512);
        assert_eq!(b.bytes_per_cluster, 4096);
        assert_eq!(b.mft_lcn, 786_432);
        assert_eq!(b.file_record_size, 1024);
    }

    #[test]
    fn boot_sector_knows_its_size() {
        let b = BootSector::parse(&sector()).unwrap();
        assert_eq!(
            (b.total_sectors, b.total_clusters()),
            (8_000_007, 1_000_000)
        );
    }

    #[test]
    fn boot_rejects_non_ntfs() {
        let mut s = sector();
        s[3..11].copy_from_slice(b"EXFAT   ");
        assert_eq!(BootSector::parse(&s).unwrap_err(), NtfsError::BadSignature);
    }

    #[test]
    fn boot_short_buffer_is_truncated() {
        assert_eq!(
            BootSector::parse(&[0u8; 20]).unwrap_err(),
            NtfsError::Truncated
        );
    }

    #[test]
    fn boot_large_cluster_encoding() {
        let mut s = sector();
        s[0x0D] = 0xF4; // 2^(256-244) = 4096 sectors per cluster
        let b = BootSector::parse(&s).unwrap();
        assert_eq!(b.bytes_per_cluster, 512 * 4096);
        assert_eq!(b.file_record_size, 1024);
    }

    #[test]
    fn boot_positive_clusters_per_record() {
        let mut s = sector();
        s[0x40] = 2; // two clusters per record
        let b = BootSector::parse(&s).unwrap();
        assert_eq!(b.file_record_size, 2 * 4096);
    }
}
