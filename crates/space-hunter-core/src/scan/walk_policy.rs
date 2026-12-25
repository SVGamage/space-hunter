//! Walk Scan decisions that need no OS calls, kept apart from `walk` so they
//! compile and are tested on every platform.

#![cfg_attr(not(windows), allow(dead_code))]

use crate::tree::NodeFlags;

// Win32 values (winnt.h / winerror.h), spelled out so this module builds
// without `windows-sys`.
pub(crate) const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
pub(crate) const FILE_ATTRIBUTE_SPARSE_FILE: u32 = 0x0000_0200;
pub(crate) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
pub(crate) const FILE_ATTRIBUTE_COMPRESSED: u32 = 0x0000_0800;
pub(crate) const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
pub(crate) const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
pub(crate) const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
pub(crate) const FILE_SUPPORTS_HARD_LINKS: u32 = 0x0040_0000;
pub(crate) const IO_REPARSE_TAG_WOF: u32 = 0x8000_0017;
const REPARSE_TAG_NAME_SURROGATE: u32 = 0x2000_0000;
/// `IO_REPARSE_TAG_CLOUD` and its 16 variants `IO_REPARSE_TAG_CLOUD_1..F`,
/// which differ only in bits 12..15.
const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0xFFFF_0FFF;
pub(crate) const ERROR_FILE_NOT_FOUND: u32 = 2;
pub(crate) const ERROR_NOT_SUPPORTED: u32 = 50;
pub(crate) const ERROR_INVALID_PARAMETER: u32 = 87;
pub(crate) const ERROR_NO_MORE_FILES: u32 = 18;

pub(crate) const CLOUD: u32 =
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_OFFLINE;

/// Whether cleanup must leave an entry to its sync provider: a placeholder
/// whose data is not all local (the [`CLOUD`] attribute bits), or a fully
/// hydrated cloud file or folder, which has none of those bits but still
/// carries an `IO_REPARSE_TAG_CLOUD*` tag. `tag` is only read when `attrs`
/// has the reparse-point bit. Walk Scan's `NodeFlags::CLOUD` stays on the
/// attribute bits alone (see [`classify`]); this is for deletion only.
pub(crate) fn is_cloud(attrs: u32, tag: u32) -> bool {
    attrs & CLOUD != 0
        || (attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
            && tag & IO_REPARSE_TAG_CLOUD_MASK == IO_REPARSE_TAG_CLOUD)
}

/// Directory-index allocation can be stale for sparse and compressed files,
/// so those get a metadata query, and so do WOF-compressed files (their
/// data lives in a backing stream the index does not count). wof.sys hides
/// WOF's reparse and sparse bits from listings, so a plain file listed with
/// content but no allocation is queried too (R14); a normal file never
/// lists that way. Never for cloud placeholders: the query must not recall
/// them. Any other reparse file is skipped: the query follows symlinks, and
/// the remaining tags (dedup, ...) keep their directory-index value. `tag`
/// is only meaningful when `attrs` has the reparse-point bit; `allocated`
/// and `logical` are the listing's sizes.
pub(crate) fn needs_allocation_query(attrs: u32, tag: u32, allocated: u64, logical: u64) -> bool {
    if attrs & CLOUD != 0 {
        return false;
    }
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return tag == IO_REPARSE_TAG_WOF;
    }
    attrs & (FILE_ATTRIBUTE_SPARSE_FILE | FILE_ATTRIBUTE_COMPRESSED) != 0
        || (allocated == 0 && logical > 0)
}

/// Walk policy for an entry: whether to descend (folders only) and the flags
/// it carries. Name-surrogate reparse points (junctions, symlinks, mount
/// points) are flagged REPARSE and never descended. Cloud folders whose
/// contents are not local (`RECALL_ON_OPEN`) are flagged CLOUD and not
/// descended either, so the sync provider is never asked to list them.
/// Other reparse folders (synced cloud folders, dedup, ...) are walked.
pub(crate) fn classify(attrs: u32, tag: u32, is_dir: bool) -> (bool, NodeFlags) {
    let mut f = NodeFlags::empty();
    let surrogate = is_name_surrogate(attrs, tag);
    if surrogate {
        f |= NodeFlags::REPARSE;
    }
    if attrs & CLOUD != 0 {
        f |= NodeFlags::CLOUD;
    }
    if is_special(attrs, tag) {
        f |= NodeFlags::SPECIAL;
    }
    if !is_dir {
        if attrs & FILE_ATTRIBUTE_COMPRESSED != 0 {
            f |= NodeFlags::COMPRESSED;
        }
        if attrs & FILE_ATTRIBUTE_SPARSE_FILE != 0 {
            f |= NodeFlags::SPARSE;
        }
    }
    let descend = is_dir && !surrogate && attrs & FILE_ATTRIBUTE_RECALL_ON_OPEN == 0;
    (descend, f)
}

/// Whether an entry is a name-surrogate reparse point (junction, symlink,
/// mount point): a link to be removed itself, never entered or followed.
/// `tag` is only read when `attrs` has the reparse-point bit.
pub(crate) fn is_name_surrogate(attrs: u32, tag: u32) -> bool {
    attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 && tag & REPARSE_TAG_NAME_SURROGATE != 0
}

/// Whether an entry is a reparse point of a kind that has no flag of its
/// own: no link, not WOF, not a cloud file. `tag` is only read when `attrs`
/// has the reparse-point bit; pass 0 when it isn't known.
pub(crate) fn is_special(attrs: u32, tag: u32) -> bool {
    attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && !is_name_surrogate(attrs, tag)
        && tag != IO_REPARSE_TAG_WOF
        && !is_cloud(attrs, tag)
}

/// Whether a failed listing call just means "no more entries". An empty
/// folder may report FILE_NOT_FOUND on the first call.
pub(crate) fn listing_ended(first_call: bool, err: u32) -> bool {
    err == ERROR_NO_MORE_FILES || (first_call && err == ERROR_FILE_NOT_FOUND)
}

/// Whether a failed first `FileIdExtdDirectoryInfo` call means the file
/// system lacks that class (FAT, exFAT, some SMB servers), so the scan
/// switches to `FileIdBothDirectoryInfo` for good.
pub(crate) fn extd_listing_unsupported(first_call: bool, err: u32) -> bool {
    first_call && (err == ERROR_INVALID_PARAMETER || err == ERROR_NOT_SUPPORTED)
}

/// `FileIdBothDirectoryInfo` carries the reparse tag in `EaSize`, and only
/// for reparse points.
pub(crate) fn both_reparse_tag(attrs: u32, ea_size: u32) -> u32 {
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        ea_size
    } else {
        0
    }
}

/// The id hard links are grouped by: the file id, when the volume has hard
/// links at all and the id is known.
pub(crate) fn link_id(file_id: u128, volume_has_hard_links: bool) -> Option<u128> {
    (volume_has_hard_links && file_id != 0).then_some(file_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ATTR_DIR: u32 = FILE_ATTRIBUTE_DIRECTORY;
    const ATTR_REPARSE_DIR: u32 = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;

    #[test]
    fn is_cloud_sees_attribute_bits_and_cloud_tags() {
        for bits in [
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        ] {
            assert!(is_cloud(bits, 0), "{bits:#x}");
        }
        // Hydrated: no recall bits, but a cloud tag (any of the 16 variants).
        for tag in [0x9000_001A, 0x9000_101A, 0x9000_F01A, 0x9000_A01A] {
            assert!(is_cloud(FILE_ATTRIBUTE_REPARSE_POINT, tag), "{tag:#x}");
            assert!(is_cloud(ATTR_REPARSE_DIR, tag), "{tag:#x}");
            // The tag counts only with the reparse-point bit.
            assert!(!is_cloud(0, tag), "{tag:#x}");
        }
        // Other tags: junction, symlink, WOF, dedup; and plain entries.
        for tag in [0xA000_0003, 0xA000_000C, IO_REPARSE_TAG_WOF, 0x8000_0013] {
            assert!(!is_cloud(ATTR_REPARSE_DIR, tag), "{tag:#x}");
        }
        assert!(!is_cloud(ATTR_DIR, 0));
        assert!(!is_cloud(FILE_ATTRIBUTE_SPARSE_FILE, 0));
    }

    #[test]
    fn classify_name_surrogates_are_flagged_and_not_descended() {
        // Junction and symlink folders.
        for tag in [0xA000_0003, 0xA000_000C] {
            let (descend, flags) = classify(ATTR_REPARSE_DIR, tag, true);
            assert!(!descend);
            assert!(flags.contains(NodeFlags::REPARSE));
        }
        // Symlink to a file.
        let (_, flags) = classify(FILE_ATTRIBUTE_REPARSE_POINT, 0xA000_000C, false);
        assert!(flags.contains(NodeFlags::REPARSE));
    }

    #[test]
    fn classify_cloud_reparse_folder_is_descended_without_reparse_flag() {
        let attrs = ATTR_REPARSE_DIR | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
        let (descend, flags) = classify(attrs, 0x9000_001A, true);
        assert!(descend);
        assert!(!flags.contains(NodeFlags::REPARSE));
        assert!(flags.contains(NodeFlags::CLOUD));
    }

    /// `IO_REPARSE_TAG_APPEXECLINK`, e.g. `python.exe` in `WindowsApps`.
    const APP_ALIAS: u32 = 0x8000_001B;

    #[test]
    fn an_app_alias_is_special() {
        let (_, flags) = classify(FILE_ATTRIBUTE_REPARSE_POINT, APP_ALIAS, false);
        assert_eq!(flags, NodeFlags::SPECIAL);
        // A folder is walked as before.
        let (descend, flags) = classify(ATTR_REPARSE_DIR, 0x8000_0013, true);
        assert_eq!((descend, flags), (true, NodeFlags::SPECIAL));
        // Without the reparse-point bit there is no tag.
        assert_eq!(classify(0, APP_ALIAS, false).1, NodeFlags::empty());
    }

    #[test]
    fn wof_cloud_and_links_are_not_special() {
        for tag in [IO_REPARSE_TAG_WOF, 0x9000_001A, 0x9000_A01A, 0xA000_000C] {
            let (_, flags) = classify(FILE_ATTRIBUTE_REPARSE_POINT, tag, false);
            assert!(!flags.contains(NodeFlags::SPECIAL), "{tag:#x}");
        }
        let recalled = FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
        assert_eq!(classify(recalled, 0, false).1, NodeFlags::CLOUD);
    }

    #[test]
    fn an_unknown_tag_is_special() {
        let (_, flags) = classify(FILE_ATTRIBUTE_REPARSE_POINT, 0, false);
        assert_eq!(flags, NodeFlags::SPECIAL);
    }

    #[test]
    fn classify_recall_on_open_folder_is_not_descended() {
        for attrs in [
            ATTR_DIR | FILE_ATTRIBUTE_RECALL_ON_OPEN,
            ATTR_REPARSE_DIR | FILE_ATTRIBUTE_RECALL_ON_OPEN,
            ATTR_REPARSE_DIR | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        ] {
            let (descend, flags) = classify(attrs, 0x9000_001A, true);
            assert!(!descend, "{attrs:#x}");
            assert_eq!(flags, NodeFlags::CLOUD, "{attrs:#x}");
        }
        // A RECALL_ON_OPEN file is just a cloud file.
        let (descend, flags) = classify(FILE_ATTRIBUTE_RECALL_ON_OPEN, 0, false);
        assert!(!descend);
        assert_eq!(flags, NodeFlags::CLOUD);
    }

    #[test]
    fn classify_plain_entries() {
        assert_eq!(classify(ATTR_DIR, 0, true), (true, NodeFlags::empty()));
        assert_eq!(classify(0, 0, false), (false, NodeFlags::empty()));
        let (_, f) = classify(
            FILE_ATTRIBUTE_SPARSE_FILE | FILE_ATTRIBUTE_COMPRESSED,
            0,
            false,
        );
        assert_eq!(f, NodeFlags::SPARSE | NodeFlags::COMPRESSED);
    }

    /// The attribute/tag rules, for a file whose listed sizes look normal.
    fn needs_allocation_query(attrs: u32, tag: u32) -> bool {
        super::needs_allocation_query(attrs, tag, 4096, 4000)
    }

    #[test]
    fn allocation_query_for_files_listed_with_content_but_no_allocation() {
        let q = super::needs_allocation_query;
        // What a WOF file looks like through wof.sys.
        assert!(q(0, 0, 0, 4 << 20));
        assert!(q(0x20, 0, 0, 1)); // ARCHIVE only
        // Empty file: nothing to find.
        assert!(!q(0, 0, 0, 0));
        // Normal allocation: no query.
        assert!(!q(0, 0, 4096, 4000));
        for cloud in [
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_OFFLINE,
        ] {
            assert!(!q(cloud, 0, 0, 1 << 20));
        }
        for tag in [0xA000_000C, 0xA000_0003, 0x8000_0013, 0x9000_001A, 0] {
            assert!(!q(FILE_ATTRIBUTE_REPARSE_POINT, tag, 0, 1 << 20));
        }
    }

    #[test]
    fn allocation_query_only_for_local_sparse_compressed_or_wof() {
        assert!(needs_allocation_query(FILE_ATTRIBUTE_SPARSE_FILE, 0));
        assert!(needs_allocation_query(FILE_ATTRIBUTE_COMPRESSED, 0));
        assert!(!needs_allocation_query(0, 0));
        for a in [FILE_ATTRIBUTE_COMPRESSED, FILE_ATTRIBUTE_SPARSE_FILE, 0] {
            // Symlinks, junctions, dedup, cloud tags: never.
            for tag in [0xA000_000C, 0xA000_0003, 0x8000_0013, 0x9000_001A, 0] {
                assert!(!needs_allocation_query(
                    a | FILE_ATTRIBUTE_REPARSE_POINT,
                    tag
                ));
            }
            // WOF: always, whatever else is set.
            assert!(needs_allocation_query(
                a | FILE_ATTRIBUTE_REPARSE_POINT,
                IO_REPARSE_TAG_WOF
            ));
        }
        // A WOF tag without the reparse bit is not a tag at all.
        assert!(!needs_allocation_query(0, IO_REPARSE_TAG_WOF));
        for cloud in [
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_OFFLINE,
        ] {
            assert!(!needs_allocation_query(
                FILE_ATTRIBUTE_SPARSE_FILE | cloud,
                0
            ));
            assert!(!needs_allocation_query(
                FILE_ATTRIBUTE_COMPRESSED | cloud,
                0
            ));
            assert!(!needs_allocation_query(
                FILE_ATTRIBUTE_REPARSE_POINT | cloud,
                IO_REPARSE_TAG_WOF
            ));
        }
    }

    #[test]
    fn listing_errors_are_not_swallowed() {
        assert!(listing_ended(false, ERROR_NO_MORE_FILES));
        assert!(listing_ended(true, ERROR_NO_MORE_FILES));
        // FILE_NOT_FOUND means empty only on the first call.
        assert!(listing_ended(true, ERROR_FILE_NOT_FOUND));
        assert!(!listing_ended(false, ERROR_FILE_NOT_FOUND));
        // ACCESS_DENIED (5) and anything else is a failure.
        assert!(!listing_ended(true, 5));
        assert!(!listing_ended(false, 5));
    }

    #[test]
    fn extd_class_falls_back_only_on_a_first_call_rejection() {
        assert!(extd_listing_unsupported(true, ERROR_INVALID_PARAMETER));
        assert!(extd_listing_unsupported(true, ERROR_NOT_SUPPORTED));
        assert!(!extd_listing_unsupported(false, ERROR_INVALID_PARAMETER));
        assert!(!extd_listing_unsupported(false, ERROR_NOT_SUPPORTED));
        for other in [5, ERROR_NO_MORE_FILES, ERROR_FILE_NOT_FOUND] {
            assert!(!extd_listing_unsupported(true, other));
        }
    }

    #[test]
    fn both_class_tag_comes_from_ea_size_for_reparse_points_only() {
        assert_eq!(
            both_reparse_tag(FILE_ATTRIBUTE_REPARSE_POINT, 0xA000_0003),
            0xA000_0003
        );
        // Otherwise EaSize is an EA length, not a tag.
        assert_eq!(both_reparse_tag(0, 0xA000_0003), 0);
    }

    #[test]
    fn link_ids_need_hard_link_support_and_a_known_id() {
        assert_eq!(link_id(42, true), Some(42));
        assert_eq!(link_id(42, false), None);
        assert_eq!(link_id(0, true), None);
    }
}
