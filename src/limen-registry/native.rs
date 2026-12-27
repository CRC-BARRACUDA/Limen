//! Native code among a module's files: a library or a program, told by
//! what the file is and not by what the manifest says of the module.
//!
//! An organization's public version is scripts only. The website refuses
//! such a publication, and Limen does not rely on that: it looks too.

use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result};

/// The first file under `dir` that is native code, with why: its path from
/// `dir`, and what it is. `None`: scripts and data only.
///
/// A file is native code by its name — a library's or a program's suffix,
/// on whichever system — or by how it begins: ELF, PE, Mach-O. Links are
/// not followed: one is judged by its own name.
pub(crate) fn native_code_in(dir: &Path) -> Result<Option<String>> {
    let mut found = Vec::new();
    look(dir, dir, &mut found)?;
    found.sort();
    Ok(found.into_iter().next())
}

fn look(root: &Path, dir: &Path, found: &mut Vec<String>) -> Result<()> {
    let entries = std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?;
    for entry in entries {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .with_context(|| format!("reading {}", path.display()))?;
        if kind.is_dir() {
            look(root, &path, found)?;
            continue;
        }
        let shown = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if let Some(what) = by_name(&name) {
            found.push(format!("{shown}, {what}"));
        } else if kind.is_file()
            && let Some(what) = by_content(&path)?
        {
            found.push(format!("{shown}, {what}"));
        }
    }
    Ok(())
}

/// What a file of this name (in lower case) is, when the name says it is
/// native code: `libx.so`, `libx.so.1.2`, `x.dll`, `x.dylib`, a Python or
/// Node extension, a Windows program.
fn by_name(name: &str) -> Option<&'static str> {
    const LIBRARY: [&str; 5] = [".so", ".dll", ".dylib", ".pyd", ".node"];
    if LIBRARY.iter().any(|suffix| name.ends_with(suffix)) {
        return Some("a library by its name");
    }
    // A versioned library: `.so.` and then numbers.
    if let Some((_, version)) = name.rsplit_once(".so.")
        && !version.is_empty()
        && version.chars().all(|c| c.is_ascii_digit() || c == '.')
    {
        return Some("a library by its name");
    }
    name.ends_with(".exe").then_some("a program by its name")
}

/// What the file is by how it begins, when that is native code.
fn by_content(path: &Path) -> Result<Option<&'static str>> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("reading {}", path.display()))?;
    let mut head = [0u8; 64];
    let mut got = 0;
    while got < head.len() {
        match file.read(&mut head[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }
    let head = &head[..got];
    if head.starts_with(b"\x7fELF") {
        return Ok(Some("native code (ELF)"));
    }
    const MACH_O: [[u8; 4]; 4] = [
        [0xfe, 0xed, 0xfa, 0xce],
        [0xfe, 0xed, 0xfa, 0xcf],
        [0xce, 0xfa, 0xed, 0xfe],
        [0xcf, 0xfa, 0xed, 0xfe],
    ];
    if MACH_O.iter().any(|magic| head.starts_with(magic)) {
        return Ok(Some("native code (Mach-O)"));
    }
    // Mach-O for several machines begins as a Java class does; what
    // follows is how many machines — a few — where a class has its
    // version, 45 and up.
    if head.starts_with(&[0xca, 0xfe, 0xba, 0xbe])
        && head.len() >= 8
        && u32::from_be_bytes([head[4], head[5], head[6], head[7]]) < 45
    {
        return Ok(Some("native code (Mach-O)"));
    }
    // A Windows program or library: "MZ", and where it points, "PE".
    if head.starts_with(b"MZ") && head.len() >= 64 {
        use std::io::{Seek, SeekFrom};
        let at = u32::from_le_bytes([head[60], head[61], head[62], head[63]]);
        let mut mark = [0u8; 4];
        if file.seek(SeekFrom::Start(u64::from(at))).is_ok()
            && file.read_exact(&mut mark).is_ok()
            && mark == *b"PE\0\0"
        {
            return Ok(Some("native code (PE)"));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str, bytes: &[u8]) -> Option<String> {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "limen-registry-native-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        ));
        std::fs::create_dir_all(dir.join("deep/er")).unwrap();
        std::fs::write(dir.join("module.toml"), "[module]\n").unwrap();
        std::fs::write(dir.join("deep/er").join(name), bytes).unwrap();
        let found = native_code_in(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        found
    }

    #[test]
    fn native_code_is_told_by_the_name_and_by_how_the_file_begins() {
        // By the name, whatever is in it and whichever the system.
        for name in [
            "libx.so",
            "X.DLL",
            "x.dylib",
            "x.pyd",
            "x.node",
            "libx.so.1.2",
            "x.exe",
        ] {
            let said = found(name, b"print('hello')").unwrap_or_else(|| panic!("{name}"));
            assert!(said.starts_with(&format!("deep/er/{name}, ")), "{said}");
        }
        // By how it begins, whatever it is called.
        let mut pe = vec![0u8; 0x90];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 0x80;
        pe[0x80..0x84].copy_from_slice(b"PE\0\0");
        for (bytes, what) in [
            (b"\x7fELF\x02\x01\x01".to_vec(), "ELF"),
            (vec![0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1], "Mach-O"),
            (vec![0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 2], "Mach-O"),
            (pe, "PE"),
        ] {
            let said = found("helper.py", &bytes).unwrap_or_else(|| panic!("{what}"));
            assert_eq!(said, format!("deep/er/helper.py, native code ({what})"));
        }
        // Scripts and data are not: a text that begins "MZ", a Java class,
        // a name that only looks like one, an empty file.
        let class = [0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 52];
        for (name, bytes) in [
            ("main.py", &b"import os\n"[..]),
            (
                "notes.txt",
                &b"MZ is how a text may begin, sixty-four bytes of it and more, as here."[..],
            ),
            ("Main.class", &class[..]),
            ("also.so.txt", &b"text"[..]),
            ("lib.so.backup", &b"text"[..]),
            ("empty", &b""[..]),
        ] {
            assert_eq!(found(name, bytes), None, "{name}");
        }
    }
}
