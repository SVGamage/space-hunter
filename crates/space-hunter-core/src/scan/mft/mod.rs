//! MFT Scan: the fast path when elevated on NTFS.
//!
//! Reads the volume's Master File Table directly from `\\.\X:` and turns
//! every in-use record into Tree entries. One reader thread reads the MFT in
//! 4 MiB chunks into a bounded channel (8 chunks, about 32 MiB in flight);
//! rayon workers apply fixups and parse records; the calling thread owns the
//! [`TreeBuilder`](crate::tree::TreeBuilder) through an `Assembler`, which
//! also merges extension records into their base.
//!
//! The parsing and layout halves are pure and compile on every platform so
//! they can be tested anywhere; [`mft_scan`] itself is Windows only.

#![cfg_attr(not(windows), allow(dead_code))]

mod layout;
mod records;

#[cfg(windows)]
mod io;
#[cfg(windows)]
mod pipeline;

#[cfg(windows)]
pub use pipeline::mft_scan;
#[cfg(windows)]
pub(super) use pipeline::mft_scan_with_stats;

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use crate::scan::ScanMethod;
    use crate::scan::{CancelToken, ScanError, ScanOptions, ScanProgress, scan};
    use crate::tree::{NodeFlags, NodeId, Tree};
    use crate::volume::{VolumeInfo, is_elevated, list_volumes};
    use std::fs;
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn system_volume() -> VolumeInfo {
        let root = format!("{}\\", std::env::var("SystemDrive").unwrap());
        list_volumes()
            .into_iter()
            .find(|v| v.root.eq_ignore_ascii_case(&root))
            .expect("system volume listed")
    }

    #[test]
    fn mft_scan_requires_ntfs() {
        let vol = VolumeInfo {
            file_system: "FAT32".into(),
            ..system_volume()
        };
        let r = mft_scan(&vol, &ScanProgress::default(), &CancelToken::default());
        assert!(matches!(r, Err(ScanError::NotNtfs)));
    }

    #[test]
    fn mft_scan_of_system_volume_is_plausible() {
        if !is_elevated() {
            return;
        }
        let vol = system_volume();
        let opts = ScanOptions {
            force_method: Some(ScanMethod::Mft),
        };
        let r = scan(
            &vol,
            &opts,
            &ScanProgress::default(),
            &CancelToken::default(),
        )
        .unwrap();
        let t = &r.tree;
        let root = t.root();
        // Written past libtest's capture so the CI log shows it.
        let _ = writeln!(
            std::io::stderr(),
            "MFT_SCAN_STATS: {} nodes, {} files, {} bytes allocated, unaccounted {} of used {}, elapsed {:?}",
            t.len(),
            t.file_count(root),
            t.sizes(root).allocated,
            r.unaccounted,
            vol.used_bytes(),
            r.elapsed
        );
        assert_eq!(r.method, ScanMethod::Mft);
        assert!(t.file_count(root) > 10_000, "{} files", t.file_count(root));
        assert!(
            r.unaccounted < vol.used_bytes() / 2,
            "unaccounted {} of used {}",
            r.unaccounted,
            vol.used_bytes()
        );
        assert!(
            t.children(root)
                .any(|c| t.name_lossy(c).eq_ignore_ascii_case("Windows")),
            "no Windows folder under the root"
        );
    }

    #[test]
    fn mft_scan_stops_when_cancelled() {
        let cancel = CancelToken::default();
        cancel.cancel();
        let r = mft_scan(&system_volume(), &ScanProgress::default(), &cancel);
        assert!(matches!(r, Err(ScanError::Cancelled)));
    }

    #[test]
    fn forced_mft_without_elevation_needs_elevation() {
        if is_elevated() {
            return;
        }
        let opts = ScanOptions {
            force_method: Some(ScanMethod::Mft),
        };
        let r = scan(
            &system_volume(),
            &opts,
            &ScanProgress::default(),
            &CancelToken::default(),
        );
        assert!(matches!(r, Err(ScanError::NeedsElevation)));
    }

    /// Fixture folder at the root of the system volume, removed on drop.
    struct Fixture {
        dir: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = Command::new("cmd")
                .arg("/C")
                .arg("rmdir")
                .arg(self.dir.join("j"))
                .output();
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// Writes dirty NTFS metadata to disk so raw MFT reads see the fixture.
    fn flush_volume(root: &str) {
        use windows_sys::Win32::Foundation::{
            CloseHandle, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
        };
        use windows_sys::Win32::Storage::FileSystem::{
            CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, FlushFileBuffers, OPEN_EXISTING,
        };
        let device = format!(r"\\.\{}", root.trim_end_matches('\\'));
        let wide: Vec<u16> = device.encode_utf16().chain(Some(0)).collect();
        // SAFETY: NUL-terminated path; the handle is closed below.
        unsafe {
            let h = CreateFileW(
                wide.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            assert_ne!(h, INVALID_HANDLE_VALUE, "open volume for flush");
            assert_ne!(FlushFileBuffers(h), 0, "flush volume");
            CloseHandle(h);
        }
    }

    fn child(t: &Tree, parent: NodeId, name: &str) -> NodeId {
        t.children(parent)
            .find(|&c| t.name_lossy(c).eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("no child {name}"))
    }

    /// Lines describing a subtree: kind, flags (EXTRA_LINK included: the
    /// counted link is the same in both scanners) and sizes (folder totals).
    fn describe(t: &Tree, id: NodeId, prefix: &str, out: &mut Vec<String>) {
        for c in t.children(id) {
            let path = format!("{prefix}\\{}", t.name_lossy(c));
            let flags = t.flags(c);
            let s = t.sizes(c);
            out.push(format!(
                "{path} {:?} {:?} alloc={} logical={}",
                t.kind(c),
                flags,
                s.allocated,
                s.logical
            ));
            describe(t, c, &path, out);
        }
    }

    /// Writes a fixture folder to the root of the system drive, so it runs
    /// only with `SPACE_HUNTER_SYSTEM_TESTS=1` (set in CI) and elevation.
    #[test]
    fn mft_scan_matches_walk_scan_on_a_fixture() {
        if std::env::var("SPACE_HUNTER_SYSTEM_TESTS").as_deref() != Ok("1") {
            eprintln!("skipped: set SPACE_HUNTER_SYSTEM_TESTS=1 to run");
            return;
        }
        if !is_elevated() {
            return;
        }
        let vol = system_volume();
        let dir = Path::new(&vol.root).join(format!("sh-mft-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("d").join("deep")).unwrap();
        let f = Fixture { dir: dir.clone() };
        fs::write(f.dir.join("tiny.txt"), b"hi").unwrap();
        fs::write(f.dir.join("big.bin"), vec![7u8; 300_000]).unwrap();
        fs::write(
            f.dir.join("d").join("deep").join("mid.bin"),
            vec![1u8; 5000],
        )
        .unwrap();
        fs::write(f.dir.join("A Long File Name.txt"), vec![2u8; 9000]).unwrap();
        fs::write(f.dir.join("ads.txt:stream"), vec![3u8; 70_000]).unwrap();
        fs::hard_link(f.dir.join("big.bin"), f.dir.join("d").join("link.bin")).unwrap();
        fs::create_dir(f.dir.join("target")).unwrap();
        fs::write(f.dir.join("target").join("t.bin"), vec![4u8; 4096]).unwrap();
        let out = Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(f.dir.join("j"))
            .arg(f.dir.join("target"))
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink failed");
        // Enough long-named links to push $FILE_NAMEs into extension records.
        fs::create_dir(f.dir.join("links")).unwrap();
        fs::write(f.dir.join("links").join("base.bin"), vec![5u8; 20_000]).unwrap();
        for i in 0..150 {
            let name = format!("{i:03}-{}", "n".repeat(120));
            fs::hard_link(
                f.dir.join("links").join("base.bin"),
                f.dir.join("links").join(name),
            )
            .unwrap();
        }
        // NTFS-compressed and sparse files.
        let text = "space hunter ".repeat(40_000);
        fs::write(f.dir.join("packed.txt"), &text).unwrap();
        let out = Command::new("compact")
            .arg("/c")
            .arg(f.dir.join("packed.txt"))
            .output()
            .unwrap();
        assert!(out.status.success(), "compact failed");
        let sparse = f.dir.join("sparse.bin");
        fs::write(&sparse, vec![9u8; 1 << 20]).unwrap();
        for args in [vec!["sparse", "setflag"], vec!["sparse", "setrange"]] {
            let mut c = Command::new("fsutil");
            c.args(&args).arg(&sparse);
            if args[1] == "setrange" {
                c.args(["0", "983040"]);
            }
            assert!(c.output().unwrap().status.success(), "fsutil {args:?}");
        }
        flush_volume(&vol.root);

        let walk =
            crate::scan::walk_scan(&f.dir, &ScanProgress::default(), &CancelToken::default())
                .unwrap();
        let (mft, stats, _) =
            pipeline::mft_scan_with_stats(&vol, &ScanProgress::default(), &CancelToken::default())
                .unwrap();
        // Written past libtest's capture so the CI log shows it.
        let _ = writeln!(std::io::stderr(), "MFT_SCAN_RECORD_STATS: {stats:?}");
        let node = child(
            &mft,
            mft.root(),
            f.dir.file_name().unwrap().to_str().unwrap(),
        );

        let (mut a, mut b) = (Vec::new(), Vec::new());
        describe(&walk, walk.root(), "", &mut a);
        describe(&mft, node, "", &mut b);
        a.sort();
        b.sort();
        assert_eq!(b, a, "MFT (left) vs Walk (right)");
        assert_eq!(mft.sizes(node), walk.sizes(walk.root()));
        assert_eq!(mft.file_count(node), walk.file_count(walk.root()));
        let packed = child(&mft, node, "packed.txt");
        assert!(mft.flags(packed).contains(NodeFlags::COMPRESSED));
        assert!(mft.sizes(packed).allocated < mft.sizes(packed).logical);
        let sparse = child(&mft, node, "sparse.bin");
        assert!(mft.flags(sparse).contains(NodeFlags::SPARSE));
        assert_eq!(mft.children(child(&mft, node, "links")).len(), 151);
        // "big.bin" sorts before "d\link.bin", so it is the counted link.
        assert!(
            !mft.flags(child(&mft, node, "big.bin"))
                .contains(NodeFlags::EXTRA_LINK)
        );
        assert!(
            mft.flags(child(&mft, child(&mft, node, "d"), "link.bin"))
                .contains(NodeFlags::EXTRA_LINK)
        );
    }
}
