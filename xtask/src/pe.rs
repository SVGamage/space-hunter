//! Reads what an .exe says about itself, without running it. Only 64-bit
//! files; anything unexpected is an error and never a panic.

pub const X64: u16 = 0x8664;
pub const ARM64: u16 = 0xaa64;

pub const RT_GROUP_ICON: u32 = 14;
pub const RT_VERSION: u32 = 16;
pub const RT_MANIFEST: u32 = 24;

const IMPORTS: usize = 1;
const RESOURCES: usize = 2;
const LOAD_CONFIG: usize = 10;
const DELAYED_IMPORTS: usize = 13;

pub struct Pe<'a> {
    bytes: &'a [u8],
    machine: u16,
    /// Address, size and place in the file of each section.
    sections: Vec<(u32, u32, u32)>,
    /// Address of each data directory; 0 if there is none.
    directories: Vec<u32>,
}

/// A resource: its type, its number (0 if it has a name), and what is in it.
pub type Resource<'a> = (u32, u32, &'a [u8]);

type Result<T> = std::result::Result<T, String>;

impl<'a> Pe<'a> {
    pub fn read(bytes: &'a [u8]) -> Result<Self> {
        if !bytes.starts_with(b"MZ") {
            return Err("not an .exe".into());
        }
        let pe = u32_at(bytes, 60)? as usize;
        if part(bytes, pe, 4)? != b"PE\0\0" {
            return Err("not a Windows .exe".into());
        }
        let machine = u16_at(bytes, pe + 4)?;
        let count = u16_at(bytes, pe + 6)? as usize;
        let optional = pe + 24;
        if u16_at(bytes, optional)? != 0x20b {
            return Err("not a 64-bit .exe".into());
        }
        let table = optional + u16_at(bytes, pe + 20)? as usize;
        let section = |i: usize| {
            let at = table + 40 * i;
            let size = u32_at(bytes, at + 8)?.max(u32_at(bytes, at + 16)?);
            Ok((u32_at(bytes, at + 12)?, size, u32_at(bytes, at + 20)?))
        };
        let sections = (0..count).map(section).collect::<Result<_>>()?;
        let directories = u32_at(bytes, optional + 108)?.min(16) as usize;
        let directories = (0..directories).map(|i| u32_at(bytes, optional + 112 + 8 * i));
        let directories = directories.collect::<Result<_>>()?;
        Ok(Pe {
            bytes,
            machine,
            sections,
            directories,
        })
    }

    pub fn machine(&self) -> u16 {
        self.machine
    }

    /// The DLLs it loads, at the start or on first use, in lower case.
    pub fn imports(&self) -> Result<Vec<String>> {
        let mut all = self.imports_at_start()?;
        all.extend(self.names(DELAYED_IMPORTS, 32, 4)?);
        Ok(all)
    }

    /// Those that Windows loads before the program runs.
    pub fn imports_at_start(&self) -> Result<Vec<String>> {
        self.names(IMPORTS, 20, 12)
    }

    /// The names in a table of imports, whose entries have `entry` bytes with
    /// the address of the name at `name`.
    fn names(&self, directory: usize, entry: usize, name: usize) -> Result<Vec<String>> {
        let mut all = Vec::new();
        let Some(mut at) = self.directory(directory)? else {
            return Ok(all);
        };
        loop {
            let address = u32_at(self.bytes, at + name)?;
            if address == 0 {
                return Ok(all);
            }
            let text = &self.bytes[self.place(address)?..];
            let end = text
                .iter()
                .position(|b| *b == 0)
                .ok_or("a name has no end")?;
            all.push(String::from_utf8_lossy(&text[..end]).to_lowercase());
            at += entry;
        }
    }

    /// Where Windows may look for the imported DLLs (`/DEPENDENTLOADFLAG`).
    pub fn dependent_load_flags(&self) -> Result<u16> {
        match self.directory(LOAD_CONFIG)? {
            Some(at) => u16_at(self.bytes, at + 78),
            None => Ok(0),
        }
    }

    pub fn resources(&self) -> Result<Vec<Resource<'a>>> {
        let mut all = Vec::new();
        let Some(root) = self.directory(RESOURCES)? else {
            return Ok(all);
        };
        // Always three levels: type, number, language.
        for (kind, types) in self.entries(root, 0)? {
            for (number, languages) in self.entries(root, types)? {
                for (_, data) in self.entries(root, languages)? {
                    let at = root + data as usize;
                    let start = self.place(u32_at(self.bytes, at)?)?;
                    let size = u32_at(self.bytes, at + 4)? as usize;
                    all.push((kind, number, part(self.bytes, start, size)?));
                }
            }
        }
        Ok(all)
    }

    /// Number and target of each entry in a folder of the resources.
    fn entries(&self, root: usize, folder: u32) -> Result<Vec<(u32, u32)>> {
        let at = root + folder as usize;
        let named = u16_at(self.bytes, at + 12)? as usize;
        let numbered = u16_at(self.bytes, at + 14)? as usize;
        let entry = |i: usize| {
            let number = u32_at(self.bytes, at + 16 + 8 * i)?;
            let target = u32_at(self.bytes, at + 20 + 8 * i)?;
            // The highest bit marks a name, and a folder.
            let number = if number >> 31 == 1 { 0 } else { number };
            Ok((number, target & 0x7fff_ffff))
        };
        (0..named + numbered).map(entry).collect()
    }

    fn directory(&self, i: usize) -> Result<Option<usize>> {
        match self.directories.get(i) {
            Some(0) | None => Ok(None),
            Some(address) => self.place(*address).map(Some),
        }
    }

    /// Where in the file an address in memory comes from.
    fn place(&self, address: u32) -> Result<usize> {
        let inside = |(start, size, _): &&(u32, u32, u32)| {
            address >= *start && u64::from(address) < u64::from(*start) + u64::from(*size)
        };
        let section = self.sections.iter().find(inside);
        let (start, _, file) = section.ok_or("an address outside of the .exe")?;
        let place = (address - start) as usize + *file as usize;
        if place < self.bytes.len() {
            Ok(place)
        } else {
            Err("the .exe is cut off".into())
        }
    }
}

fn part(bytes: &[u8], at: usize, size: usize) -> Result<&[u8]> {
    let end = at.checked_add(size).ok_or("the .exe is damaged")?;
    bytes.get(at..end).ok_or("the .exe is cut off".into())
}

pub fn u16_at(bytes: &[u8], at: usize) -> Result<u16> {
    let b = part(bytes, at, 2)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

pub fn u32_at(bytes: &[u8], at: usize) -> Result<u32> {
    let b = part(bytes, at, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn reads_the_processor_type() {
        // This test itself is an .exe.
        let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let pe = Pe::read(&bytes).unwrap();
        let here = if cfg!(target_arch = "aarch64") {
            ARM64
        } else {
            X64
        };
        assert_eq!(pe.machine(), here);
        assert!(pe.imports().unwrap().contains(&"kernel32.dll".to_string()));
        assert_eq!(pe.dependent_load_flags().unwrap(), 0);
        pe.resources().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn finds_the_resources_of_a_windows_program() {
        let windows = std::env::var("SystemRoot").unwrap();
        let bytes = std::fs::read(format!(r"{windows}\regedit.exe")).unwrap();
        let resources = Pe::read(&bytes).unwrap().resources().unwrap();
        for kind in [RT_GROUP_ICON, RT_VERSION, RT_MANIFEST] {
            assert!(
                resources.iter().any(|r| r.0 == kind && !r.2.is_empty()),
                "{kind}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_damaged_file_is_an_error() {
        let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        for end in [0, 1, 2, 61, 64, 200, 400, 600, 1000, 5000] {
            if let Ok(pe) = Pe::read(&bytes[..end]) {
                assert!(pe.imports().is_err(), "{end}");
            }
        }
    }
}
