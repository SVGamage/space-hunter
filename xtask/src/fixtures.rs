//! `cargo xtask fixtures create|destroy`: a 256 MB NTFS VHDX full of awkward
//! files, used by the MFT-vs-Walk equivalence test (plus a `cleanup` layout
//! for the cleanup end-to-end test), and a 64 MB exFAT VHDX
//! for Walk Scan on a non-NTFS volume. Windows only.

#[cfg(not(windows))]
pub fn create() {
    eprintln!("fixtures: Windows only");
    std::process::exit(1);
}

#[cfg(not(windows))]
pub fn destroy() {
    eprintln!("fixtures: Windows only");
    std::process::exit(1);
}

#[cfg(windows)]
pub use imp::{create, destroy};

#[cfg(windows)]
mod imp {
    use std::fs::{self, File, OpenOptions};
    use std::io::{Seek, SeekFrom, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{FSCTL_SET_COMPRESSION, FSCTL_SET_SPARSE};

    /// Must match `FRAGMENT_BYTES` in the equivalence test.
    const FRAGMENT_COUNT: usize = 2000;
    const FRAGMENT_CHUNK: usize = 4096;
    const MANY_FILES: usize = 5000;
    /// Must match `WOF_BYTES` in the equivalence test.
    const WOF_BYTES: usize = 4 << 20;
    /// Must match `EXFAT_FILES` in the equivalence test.
    const EXFAT_FILES: [(&str, usize); 4] = [
        ("a.txt", 1000),
        ("dir\\b.bin", 100_000),
        ("dir\\sub\\c.txt", 12_345),
        ("dir\\sub\\empty.bin", 0),
    ];

    const NTFS_VHDX: &str = "fixture.vhdx";
    const EXFAT_VHDX: &str = "fixture-exfat.vhdx";

    fn vhdx_path(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root")
            .join("fixtures")
            .join("out")
            .join(name)
    }

    fn diskpart(script: &str) -> bool {
        let file = std::env::temp_dir().join(format!("sh-diskpart-{}.txt", std::process::id()));
        fs::write(&file, script).expect("write diskpart script");
        let status = Command::new("diskpart")
            .arg("/s")
            .arg(&file)
            .status()
            .expect("run diskpart");
        let _ = fs::remove_file(&file);
        status.success()
    }

    fn free_letter() -> char {
        // SAFETY: plain query with no arguments.
        let mask = unsafe { GetLogicalDrives() };
        ('D'..='Z')
            .rev()
            .find(|c| mask & (1 << (*c as u32 - 'A' as u32)) == 0)
            .expect("no free drive letter")
    }

    fn destroy_disk(name: &str) {
        let vhdx = vhdx_path(name);
        if vhdx.exists() {
            let p = vhdx.display();
            // Best effort: fails harmlessly when not attached.
            diskpart(&format!("select vdisk file=\"{p}\"\ndetach vdisk\n"));
            for _ in 0..10 {
                if fs::remove_file(&vhdx).is_ok() || !vhdx.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
    }

    pub fn destroy() {
        destroy_disk(NTFS_VHDX);
        destroy_disk(EXFAT_VHDX);
        println!("fixtures destroyed");
    }

    /// Creates, formats and mounts a VHDX; returns its root (e.g. `X:\`).
    fn create_disk(name: &str, megabytes: u32, fs_name: &str, label: &str) -> PathBuf {
        let vhdx = vhdx_path(name);
        fs::create_dir_all(vhdx.parent().unwrap()).expect("create fixtures/out");
        let letter = free_letter();
        let ok = diskpart(&format!(
            "create vdisk file=\"{}\" maximum={megabytes} type=expandable\n\
             attach vdisk\n\
             create partition primary\n\
             format fs={fs_name} quick label={label}\n\
             assign letter={letter}\n",
            vhdx.display()
        ));
        if !ok {
            destroy();
            eprintln!("diskpart failed ({fs_name})");
            std::process::exit(1);
        }
        let root = PathBuf::from(format!("{letter}:\\"));
        for _ in 0..40 {
            if root.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        root
    }

    fn letter_of(root: &Path) -> String {
        root.display()
            .to_string()
            .trim_end_matches('\\')
            .to_string()
    }

    pub fn create() {
        destroy();
        let ntfs = create_disk(NTFS_VHDX, 256, "ntfs", "SHFIX");
        populate(&ntfs);
        let exfat = create_disk(EXFAT_VHDX, 64, "exfat", "SHEXFAT");
        populate_exfat(&exfat);
        println!("SPACE_HUNTER_FIXTURE={}", letter_of(&ntfs));
        println!("SPACE_HUNTER_FIXTURE_EXFAT={}", letter_of(&exfat));
    }

    fn populate_exfat(root: &Path) {
        fs::create_dir_all(root.join("dir").join("sub")).unwrap();
        fs::create_dir(root.join("emptydir")).unwrap();
        for (path, len) in EXFAT_FILES {
            fs::write(root.join(path), vec![b'e'; len]).unwrap();
        }
    }

    fn ioctl(file: &File, code: u32, input: &[u8]) {
        let mut ret = 0u32;
        // SAFETY: the handle is live for the call; the input buffer is valid.
        let ok = unsafe {
            DeviceIoControl(
                file.as_raw_handle() as _,
                code,
                input.as_ptr().cast(),
                input.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut ret,
                std::ptr::null_mut(),
            )
        };
        assert_ne!(
            ok,
            0,
            "ioctl {code:#x} failed: {}",
            std::io::Error::last_os_error()
        );
    }

    /// The compression ioctl needs both read and write access.
    fn create_rw(path: &Path) -> File {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(path)
            .unwrap()
    }

    fn fsutil(args: &[&str]) -> String {
        let out = Command::new("fsutil")
            .args(args)
            .output()
            .expect("run fsutil");
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Writes `len` bytes to `path`, creating its folders.
    fn write_file(path: &Path, len: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'c'; len]).unwrap();
    }

    /// Sets the last write time of `path` to three days ago.
    fn make_old(path: &Path) {
        let three_days = std::time::Duration::from_secs(3 * 24 * 60 * 60);
        let when = std::time::SystemTime::now() - three_days;
        OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    /// A fake profile and Windows folder under `cleanup\` for the cleanup
    /// end-to-end test (`tests/cleanup.rs`), which deletes part of it.
    fn populate_cleanup(root: &Path) {
        let c = root.join("cleanup");
        let temp = c.join(r"Users\t\AppData\Local\Temp");
        write_file(&temp.join("old.tmp"), 20_000);
        make_old(&temp.join("old.tmp"));
        write_file(&temp.join("new.tmp"), 20_000);
        write_file(
            &c.join(
                r"Users\t\AppData\Local\Google\Chrome\User Data\Default\Cache\Cache_Data\f_000001",
            ),
            50_000,
        );
        let app = c.join(r"Users\t\code\app");
        write_file(&app.join("package.json"), 20);
        write_file(&app.join(r"node_modules\dep\index.js"), 30_000);
        write_file(&c.join(r"Users\t\code\lib\node_modules\x"), 1_000);
        write_file(&c.join(r"Windows\System32\keep.dll"), 10_000);
        write_file(&c.join(r"Windows\Temp\old.log"), 15_000);
        make_old(&c.join(r"Windows\Temp\old.log"));
        write_file(&c.join(r"outside\precious.txt"), 5_000);
        // Junctions need an absolute target.
        let out = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(app.join(r"node_modules\linked"))
            .arg(c.join("outside"))
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink (cleanup) failed");
    }

    fn populate(root: &Path) {
        // Resident file: 40 bytes.
        fs::write(root.join("tiny.txt"), [b'a'; 40]).unwrap();
        fs::write(root.join("big.bin"), vec![0x5au8; 8 << 20]).unwrap();

        // Compressed: flag set while empty, then 4 MiB of zeros.
        let mut f = create_rw(&root.join("compressed.bin"));
        ioctl(&f, FSCTL_SET_COMPRESSION, &1u16.to_le_bytes());
        f.write_all(&vec![0u8; 4 << 20]).unwrap();
        drop(f);

        // Sparse: 1 GiB logical, 4 KiB written.
        let mut f = create_rw(&root.join("sparse.bin"));
        ioctl(&f, FSCTL_SET_SPARSE, &[]);
        f.set_len(1 << 30).unwrap();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.write_all(&[1u8; 4096]).unwrap();
        drop(f);

        // Fragmented: append 4 KiB, then drop a 4 KiB filler between appends.
        fs::create_dir(root.join("fillers")).unwrap();
        let frag = root.join("fragmented.bin");
        File::create(&frag).unwrap();
        for i in 0..FRAGMENT_COUNT {
            let mut f = OpenOptions::new().append(true).open(&frag).unwrap();
            f.write_all(&[(i % 251) as u8; FRAGMENT_CHUNK]).unwrap();
            drop(f);
            fs::write(
                root.join("fillers").join(format!("f{i:04}.bin")),
                [7u8; 4096],
            )
            .unwrap();
        }

        // WOF-compressed (CompactOS style): compressible text, then compact.
        // The WOF filter is not attached to a fresh volume by default.
        let volume = root.display().to_string();
        let out = Command::new("fltmc")
            .args(["attach", "wof", volume.trim_end_matches('\\')])
            .output()
            .expect("run fltmc");
        println!(
            "fltmc attach wof: {}",
            String::from_utf8_lossy(&out.stdout).trim()
        );
        let wof = root.join("wof.bin");
        let text = b"space hunter wof fixture ".repeat(WOF_BYTES / 25 + 1);
        fs::write(&wof, &text[..WOF_BYTES]).unwrap();
        let out = Command::new("compact")
            .args(["/c", "/exe:xpress4k"])
            .arg(&wof)
            .output()
            .expect("run compact");
        println!(
            "compact /exe: {}",
            String::from_utf8_lossy(&out.stdout).trim()
        );
        assert!(out.status.success(), "compact /exe failed");

        // Hard links and a junction.
        fs::create_dir(root.join("links")).unwrap();
        fs::write(root.join("links").join("h1"), vec![3u8; 10_000]).unwrap();
        fs::hard_link(root.join("links").join("h1"), root.join("links").join("h2")).unwrap();
        let out = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(root.join("junction"))
            .arg(root.join("links"))
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink failed");

        // Deep path (over 300 characters) and a non-BMP name.
        let mut deep = root.join("deep");
        for i in 0..9 {
            deep.push(format!("level{i:02}_{}", "x".repeat(40)));
        }
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("leaf.txt"), b"deep leaf").unwrap();
        fs::write(root.join("📦.txt"), b"emoji").unwrap();

        // Many small files.
        fs::create_dir(root.join("many")).unwrap();
        for i in 0..MANY_FILES {
            fs::write(
                root.join("many").join(format!("m{i:05}.txt")),
                vec![b'm'; 10 + i % 3000],
            )
            .unwrap();
        }

        populate_cleanup(root);

        // Report fragmentation, then flush.
        let frag_s = frag.display().to_string();
        let extents = fsutil(&["file", "queryextents", &frag_s]);
        let n = extents.lines().filter(|l| l.contains("VCN")).count();
        println!("fragmented.bin extents: {n}");
        let layout = fsutil(&["file", "layout", &frag_s]);
        let attr_list = layout
            .lines()
            .any(|l| l.to_ascii_uppercase().contains("ATTRIBUTE_LIST"));
        println!("fragmented.bin has $ATTRIBUTE_LIST: {attr_list}");
        for l in layout
            .lines()
            .filter(|l| l.contains("Attribute") || l.contains("ATTRIBUTE"))
        {
            println!("  layout: {}", l.trim());
        }
        let vol = OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(3)
            .open(format!(
                r"\\.\{}",
                root.display().to_string().trim_end_matches('\\')
            ));
        if let Ok(v) = vol {
            let _ = v.sync_all();
        }
    }
}
