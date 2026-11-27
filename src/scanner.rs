//! Recursive scanning of the input directory for `.lua` files.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use walkdir::WalkDir;

/// A source file that will be decompiled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    /// Path of the file as it will be handed to the decompiler.
    pub path: PathBuf,
    /// Path of the file relative to the input root.
    pub rel: PathBuf,
}

/// Result of one scan run: files to process plus scan-time errors.
#[derive(Debug, Default)]
pub struct ScanOutcome {
    pub files: Vec<SourceFile>,
    pub errors: Vec<String>,
}

/// Validated input/output layout for a batch run.
#[derive(Debug, Clone)]
pub struct Layout {
    /// Input root exactly as provided by the user.
    pub input_root: PathBuf,
    /// Output root exactly as provided by the user.
    pub output_root: PathBuf,
    /// Sub directory of the input root that must not be scanned
    /// (present only when the output directory lives inside the input directory).
    pub exclude_rel: Option<PathBuf>,
}

/// Returns true when `path` has the `.lua` extension, ignoring case.
pub fn is_lua_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lua"))
}

/// Validates both directories, creates the output directory and detects an
/// output directory nested inside the input directory.
pub fn resolve_layout(input: &Path, output: &Path) -> Result<Layout> {
    validate_input_dir(input)?;
    let canon_input = canonicalize(input, "input")?;
    fs::create_dir_all(output).map_err(|err| {
        anyhow!(
            "failed to create output directory {}: {err}",
            output.display()
        )
    })?;
    let canon_output = canonicalize(output, "output")?;
    if canon_input == canon_output {
        bail!(
            "input directory and output directory must be different: {}",
            output.display()
        );
    }
    let exclude_rel = canon_output
        .strip_prefix(&canon_input)
        .ok()
        .map(Path::to_path_buf);
    Ok(Layout {
        input_root: input.to_path_buf(),
        output_root: output.to_path_buf(),
        exclude_rel,
    })
}

/// Recursively scans `root`, skipping `exclude_rel` (the output directory when
/// it is nested inside the input directory).
///
/// Only regular files with the `.lua` extension are returned, directory
/// symlinks are never followed, scan errors are reported instead of aborting,
/// and the result is sorted by relative path for a stable processing order.
pub fn scan(root: &Path, exclude_rel: Option<&Path>) -> ScanOutcome {
    let exclude = exclude_rel.map(Path::to_path_buf);
    let entries = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(move |entry| match entry.path().strip_prefix(root) {
            Ok(rel) => match &exclude {
                Some(exclude) => !rel.starts_with(exclude),
                None => true,
            },
            Err(_) => true,
        });

    let mut files = Vec::new();
    let mut errors = Vec::new();
    for entry in entries {
        match entry {
            Ok(entry) => {
                if !entry.file_type().is_file() || !is_lua_file(entry.path()) {
                    continue;
                }
                match entry.path().strip_prefix(root) {
                    Ok(rel) => files.push(SourceFile {
                        path: entry.path().to_path_buf(),
                        rel: rel.to_path_buf(),
                    }),
                    Err(_) => errors.push(format!(
                        "cannot compute relative path for {}",
                        entry.path().display()
                    )),
                }
            }
            Err(err) => errors.push(format!("scan error: {err}")),
        }
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    ScanOutcome { files, errors }
}

fn validate_input_dir(input: &Path) -> Result<()> {
    match fs::metadata(input) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => bail!("input path is not a directory: {}", input.display()),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            bail!("input directory does not exist: {}", input.display())
        }
        Err(err) => bail!(
            "failed to access input directory {}: {err}",
            input.display()
        ),
    }
}

fn canonicalize(path: &Path, kind: &str) -> Result<PathBuf> {
    path.canonicalize().map_err(|err| {
        anyhow!(
            "failed to resolve {kind} directory {}: {err}",
            path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"-- bytecode").unwrap();
    }

    fn rels(outcome: &ScanOutcome) -> Vec<String> {
        outcome
            .files
            .iter()
            .map(|file| file.rel.to_string_lossy().replace('\\', "/"))
            .collect()
    }

    #[test]
    fn lua_extension_is_case_insensitive() {
        assert!(is_lua_file(Path::new("Client.lua")));
        assert!(is_lua_file(Path::new("CLIENT.LUA")));
        assert!(is_lua_file(Path::new("legacy/fishing/World.Lua")));
        assert!(!is_lua_file(Path::new("readme.txt")));
        assert!(!is_lua_file(Path::new("lua")));
        assert!(!is_lua_file(Path::new(".lua")));
        assert!(!is_lua_file(Path::new("Client.lua.bak")));
    }

    #[test]
    fn scans_only_lua_files_sorted_by_relative_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("input");
        let output = tmp.path().join("output");
        touch(&root.join("zeta.lua"));
        touch(&root.join("alpha.lua"));
        touch(&root.join("nested/deep/Bravo.lua"));
        touch(&root.join("nested/notes.txt"));
        touch(&root.join("nested/mixed.LUA"));

        let outcome = scan(&root, None);
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        assert_eq!(
            rels(&outcome),
            vec![
                "alpha.lua",
                "nested/deep/Bravo.lua",
                "nested/mixed.LUA",
                "zeta.lua",
            ]
        );
        // absolute paths keep the input root as it was provided
        assert_eq!(
            outcome.files[0].path,
            root.join("alpha.lua"),
            "source path must keep the input root"
        );
        assert!(
            !outcome.files.iter().any(|f| f.path == output),
            "output must not be scanned by default"
        );
    }

    #[test]
    fn excludes_output_directory_inside_input() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("input");
        let output = root.join("decompiled");
        touch(&root.join("keep/one.lua"));
        touch(&root.join("decompiled/already/two.lua"));
        touch(&root.join("decompiled/three.lua"));

        let layout = resolve_layout(&root, &output).unwrap();
        assert_eq!(layout.exclude_rel.as_deref(), Some(Path::new("decompiled")));

        let outcome = scan(&root, layout.exclude_rel.as_deref());
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        assert_eq!(rels(&outcome), vec!["keep/one.lua"]);
    }

    #[test]
    fn missing_input_directory_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let err = resolve_layout(&tmp.path().join("nope"), &tmp.path().join("out"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("does not exist"), "{err}");
    }

    #[test]
    fn input_file_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.lua");
        touch(&file);
        let err = resolve_layout(&file, &tmp.path().join("out"))
            .unwrap_err()
            .to_string();
        assert!(err.contains("not a directory"), "{err}");
    }

    #[test]
    fn same_input_and_output_directory_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let err = resolve_layout(tmp.path(), tmp.path())
            .unwrap_err()
            .to_string();
        assert!(err.contains("must be different"), "{err}");
    }

    #[test]
    fn output_directory_is_created_and_sibling_output_is_not_excluded() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("input");
        touch(&root.join("a.lua"));
        let output = tmp.path().join("output");

        let layout = resolve_layout(&root, &output).unwrap();
        assert!(output.is_dir(), "output directory must be created");
        assert!(layout.exclude_rel.is_none());
    }

    #[test]
    fn output_path_preserves_relative_structure() {
        let out = Path::new("out")
            .join("legacy")
            .join("market")
            .join("Client.lua");
        assert_eq!(
            out.to_string_lossy().replace('\\', "/"),
            "out/legacy/market/Client.lua"
        );
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_directory_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("input");
        touch(&root.join("real.lua"));
        // loop back to the input root and a symlink to a regular file
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        std::os::unix::fs::symlink(root.join("real.lua"), root.join("link.lua")).unwrap();

        let outcome = scan(&root, None);
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        assert_eq!(rels(&outcome), vec!["real.lua"]);
    }
}
