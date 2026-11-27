//! Locates the external `luajit-decompiler-v2` executable in `PATH`.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

/// Name of the external decompiler as it appears in `PATH` (without extension).
pub const TOOL_NAME: &str = "luajit-decompiler-v2";

/// Fallback used on Windows when `PATHEXT` is not set.
#[cfg(windows)]
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// Finds `luajit-decompiler-v2` in the `PATH` of the current process.
pub fn find_decompiler() -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    #[cfg(windows)]
    let pathext: Option<OsString> =
        env::var_os("PATHEXT").or_else(|| Some(OsString::from(DEFAULT_PATHEXT)));
    #[cfg(not(windows))]
    let pathext: Option<OsString> = None;
    find_in_path(TOOL_NAME, &path, pathext.as_deref())
}

/// Searches `path_var` for `name`, honouring `PATHEXT` variants when provided.
///
/// Every directory of `path_var` is tried in order; the first regular file that
/// looks executable wins.
pub fn find_in_path(name: &str, path_var: &OsStr, pathext: Option<&OsStr>) -> Option<PathBuf> {
    let candidates = candidate_names(name, pathext);
    for dir in env::split_paths(path_var) {
        for candidate in &candidates {
            let full_path = dir.join(candidate);
            if is_executable_file(&full_path) {
                return Some(full_path);
            }
        }
    }
    None
}

/// Returns `name` plus every `PATHEXT` variant: `tool`, `tool.EXE`, `tool.BAT`, ...
pub fn candidate_names(name: &str, pathext: Option<&OsStr>) -> Vec<OsString> {
    let mut names = vec![OsString::from(name)];
    if let Some(pathext) = pathext {
        let text = pathext.to_string_lossy();
        for entry in text.split(';') {
            let extension = entry.trim().trim_start_matches('.');
            if extension.is_empty() {
                continue;
            }
            let mut candidate = OsString::from(name);
            candidate.push(format!(".{extension}"));
            names.push(candidate);
        }
    }
    names
}

/// True when `path` is a regular file that the platform considers executable.
fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    const TOOL_FILE: &str = "luajit-decompiler-v2.exe";
    #[cfg(not(windows))]
    const TOOL_FILE: &str = "luajit-decompiler-v2";

    #[cfg(windows)]
    fn pathext() -> Option<OsString> {
        Some(OsString::from(".EXE;.BAT"))
    }
    #[cfg(not(windows))]
    fn pathext() -> Option<OsString> {
        None
    }

    #[cfg(unix)]
    fn make_executable(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(path, perms).unwrap();
    }

    /// Asserts the tool was found in the expected directory. On Windows the
    /// candidate name is built from `PATHEXT`, so the extension case may differ
    /// from the name on disk (the file system is case insensitive).
    fn assert_same_tool(found: Option<PathBuf>, expected: &Path) {
        let found = found.expect("tool must be found");
        assert_eq!(found.parent(), expected.parent());
        let found_name = found.file_name().unwrap().to_string_lossy().to_lowercase();
        let expected_name = expected
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_lowercase();
        assert_eq!(found_name, expected_name);
    }

    fn path_var(dirs: &[&Path]) -> OsString {
        env::join_paths(dirs.iter().map(|dir| dir.as_os_str())).unwrap()
    }

    #[test]
    fn candidate_names_append_pathext_variants() {
        let names = candidate_names("tool", Some(OsStr::new(".EXE;.BAT")));
        assert_eq!(names.len(), 3);
        assert_eq!(names[0], OsString::from("tool"));
        assert_eq!(names[1], OsString::from("tool.EXE"));
        assert_eq!(names[2], OsString::from("tool.BAT"));
    }

    #[test]
    fn candidate_names_handle_malformed_pathext() {
        // missing leading dot, blank entry and a bare dot are all normalised
        let names = candidate_names("tool", Some(OsStr::new("exe;;.cmd;  ;.")));
        assert_eq!(
            names,
            vec![
                OsString::from("tool"),
                OsString::from("tool.exe"),
                OsString::from("tool.cmd"),
            ]
        );
    }

    #[test]
    fn candidate_names_without_pathext_only_return_the_plain_name() {
        assert_eq!(candidate_names("tool", None), vec![OsString::from("tool")]);
    }

    #[test]
    fn finds_tool_in_second_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let first = tmp.path().join("first");
        let second = tmp.path().join("second");
        fs::create_dir_all(&first).unwrap();
        fs::create_dir_all(&second).unwrap();
        let tool = second.join(TOOL_FILE);
        fs::write(&tool, b"fake").unwrap();
        #[cfg(unix)]
        make_executable(&tool);

        let found = find_in_path(
            TOOL_NAME,
            &path_var(&[first.as_path(), second.as_path()]),
            pathext().as_deref(),
        );
        assert_same_tool(found, &tool);
    }

    #[test]
    fn returns_none_when_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let found = find_in_path(
            "definitely-not-here-tool",
            &path_var(&[tmp.path()]),
            pathext().as_deref(),
        );
        assert!(found.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn ignores_files_without_executable_bit() {
        let tmp = tempfile::tempdir().unwrap();
        let tool = tmp.path().join(TOOL_FILE);
        fs::write(&tool, b"fake").unwrap();
        let mut perms = fs::metadata(&tool).unwrap().permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&tool, perms).unwrap();

        let found = find_in_path(TOOL_NAME, &path_var(&[tmp.path()]), None);
        assert!(found.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn matches_pathext_case_insensitively() {
        let tmp = tempfile::tempdir().unwrap();
        // file on disk uses lowercase, PATHEXT uses uppercase
        let tool = tmp.path().join("luajit-decompiler-v2.exe");
        fs::write(&tool, b"fake").unwrap();

        let found = find_in_path(
            TOOL_NAME,
            &path_var(&[tmp.path()]),
            Some(OsStr::new(".EXE")),
        );
        assert_same_tool(found, &tool);
    }

    #[test]
    fn directories_are_not_mistaken_for_tools() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join(TOOL_NAME)).unwrap();
        let found = find_in_path(TOOL_NAME, &path_var(&[tmp.path()]), None);
        assert!(found.is_none());
    }
}
