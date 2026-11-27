//! Detection of LuaJIT bytecode versus plain Lua source.
//!
//! The scanner picks every `.lua` file, but a project usually contains a mix
//! of compiled LuaJIT bytecode and plain source files. Only bytecode must be
//! handed to the decompiler; source files are copied verbatim.

use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// Signature of a LuaJIT bytecode dump: `ESC 'L' 'J'` followed by the bytecode
/// version (`BCDump` header, see `lj_bcdump.h`).
pub const LUAJIT_MAGIC: [u8; 3] = [0x1b, b'L', b'J'];

/// Number of leading bytes inspected when classifying a file.
///
/// LuaJIT bytecode starts with a three byte signature, and any other binary
/// format (such as standard Lua 5.1 bytecode) contains NUL bytes very early.
pub const SNIFF_LEN: usize = 8192;

/// What a `.lua` input file actually is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// Compiled LuaJIT bytecode: must be decompiled.
    LuaJitBytecode,
    /// Plain Lua source text: copied to the output unchanged.
    LuaSource,
    /// Binary content that is neither LuaJIT bytecode nor readable text.
    UnknownBinary,
}

/// Classifies the file at `path` by sniffing its first few kilobytes.
pub fn detect(path: &Path) -> io::Result<FileKind> {
    let mut file = File::open(path)?;
    let mut buffer = [0u8; SNIFF_LEN];
    let mut filled = 0;
    while filled < SNIFF_LEN {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(classify(&buffer[..filled]))
}

/// Classifies an in-memory prefix of a file.
///
/// The LuaJIT signature wins over everything else. Otherwise a NUL byte means
/// binary data (this also catches standard Lua bytecode), and everything else
/// is treated as source text. Text encoding is deliberately not validated:
/// legacy projects often store GBK/ANSI encoded source.
pub fn classify(bytes: &[u8]) -> FileKind {
    if bytes.starts_with(&LUAJIT_MAGIC) {
        FileKind::LuaJitBytecode
    } else if bytes.contains(&0) {
        FileKind::UnknownBinary
    } else {
        FileKind::LuaSource
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn luajit_bytecode_is_detected_by_its_signature() {
        assert_eq!(classify(b"\x1bLJ\x02\x00\x01"), FileKind::LuaJitBytecode);
        assert_eq!(classify(b"\x1bLJ"), FileKind::LuaJitBytecode);
        assert_eq!(
            classify(b"\x1bLJ\x01\x00\x00\x00"),
            FileKind::LuaJitBytecode
        );
    }

    #[test]
    fn plain_source_is_recognised() {
        assert_eq!(classify(b"return {}"), FileKind::LuaSource);
        assert_eq!(
            classify(b"local x = 1\r\n-- \xd6\xd0\xce\xc4 GBK comment\r\n"),
            FileKind::LuaSource
        );
        assert_eq!(classify(b"\xef\xbb\xbfreturn 1"), FileKind::LuaSource);
        assert_eq!(classify(b""), FileKind::LuaSource);
    }

    #[test]
    fn binary_without_luajit_magic_is_not_source() {
        // standard Lua 5.1 bytecode starts with ESC 'Lua'
        assert_eq!(
            classify(b"\x1bLua\x51\x00\x01\x04"),
            FileKind::UnknownBinary
        );
        assert_eq!(classify(b"\x00\x01\x02"), FileKind::UnknownBinary);
    }

    #[test]
    fn detect_reads_the_file_from_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let bytecode = write_file(tmp.path(), "a.lua", b"\x1bLJ\x02abcdef");
        let source = write_file(tmp.path(), "b.lua", b"print('hi')\n");
        let binary = write_file(tmp.path(), "c.lua", b"\x00\x01\x02");

        assert_eq!(detect(&bytecode).unwrap(), FileKind::LuaJitBytecode);
        assert_eq!(detect(&source).unwrap(), FileKind::LuaSource);
        assert_eq!(detect(&binary).unwrap(), FileKind::UnknownBinary);
    }

    #[test]
    fn detect_reports_missing_files() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(detect(&tmp.path().join("nope.lua")).is_err());
    }
}
