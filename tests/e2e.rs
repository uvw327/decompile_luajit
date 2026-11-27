//! End-to-end batch runs against a fake `luajit-decompiler-v2` placed in `PATH`.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_decompile_luajit")
}

/// Installs a fake decompiler in `dir`. It accepts `INPUT -o OUTPUT -s`,
/// writes `decompiled` into OUTPUT and fails (with stderr) for inputs whose
/// name contains `fail`.
fn install_fake_decompiler(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    #[cfg(windows)]
    {
        let script = "@echo off\r\n\
            setlocal\r\n\
            echo %~1| findstr /I /C:\"fail\" >nul\r\n\
            if not errorlevel 1 (\r\n\
            echo boom 1>&2\r\n\
            exit /b 1\r\n\
            )\r\n\
            echo decompiled>\"%~3\\%~nx1\"\r\n\
            exit /b 0\r\n";
        fs::write(dir.join("luajit-decompiler-v2.cmd"), script).unwrap();
    }
    #[cfg(not(windows))]
    {
        let script = "#!/bin/sh\n\
            case \"$1\" in\n\
            *fail*) echo boom >&2; exit 1 ;;\n\
            esac\n\
            printf 'decompiled\\n' > \"$3/$(basename \"$1\")\"\n\
            exit 0\n";
        let path = dir.join("luajit-decompiler-v2");
        fs::write(&path, script).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).unwrap();
    }
}

/// Runs the tool with `tools` prepended to `PATH`.
fn run_batch(tools: &Path, args: &[&Path]) -> Output {
    let old_path = std::env::var("PATH").unwrap_or_default();
    #[cfg(windows)]
    const LIST_SEPARATOR: char = ';';
    #[cfg(not(windows))]
    const LIST_SEPARATOR: char = ':';
    let path = format!("{}{}{}", tools.display(), LIST_SEPARATOR, old_path);
    let mut command = Command::new(binary());
    command.env("PATH", path);
    for arg in args {
        command.arg(arg);
    }
    command.output().unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"\x1bLJ\x02 bytecode").unwrap();
}

/// Every file below `root`, relative and sorted, for leftover assertions.
fn files_under(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    if root.is_dir() {
        collect(root, root, &mut found);
    }
    found.sort();
    found
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            collect(root, &path, out);
        } else {
            out.push(
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
}

fn fixture(input: &Path) {
    write(&input.join("legacy/market/Client.lua"));
    write(&input.join("legacy/fishing/World.lua"));
    write(&input.join("legacy/market/readme.txt"));
    write(&input.join("legacy/fishing/PetHelp.LUA"));
}

#[test]
fn batch_keeps_structure_skips_and_overwrites() {
    let tmp = TempDir::new().unwrap();
    let tools = tmp.path().join("tools");
    install_fake_decompiler(&tools);
    // directories with spaces exercise argument quoting
    let input = tmp.path().join("input files");
    let output = tmp.path().join("output files");
    fixture(&input);

    // first run: everything decompiles
    let out = run_batch(&tools, &[&input, &output]);
    let text = stdout(&out);
    assert!(out.status.success(), "exit code: {:?}\n{text}", out.status);
    assert!(text.contains("Found 3 Lua files."), "{text}");
    assert!(text.contains("[1/3]"), "{text}");
    assert!(text.contains("Total   : 3"), "{text}");
    assert!(text.contains("Success : 3"), "{text}");
    assert!(text.contains("Completed."), "{text}");
    // structure preserved, non-lua file untouched
    assert_eq!(
        fs::read_to_string(output.join("legacy/market/Client.lua"))
            .unwrap()
            .trim_end(),
        "decompiled"
    );
    assert!(output.join("legacy/fishing/World.lua").is_file());
    assert!(output.join("legacy/fishing/PetHelp.LUA").is_file());
    assert!(!output.join("legacy/market/readme.txt").exists());

    // second run: everything is skipped, output untouched
    fs::write(output.join("legacy/market/Client.lua"), "sentinel").unwrap();
    let out = run_batch(&tools, &[&input, &output]);
    let text = stdout(&out);
    assert!(out.status.success());
    assert!(text.contains("Skipped : 3"), "{text}");
    assert!(text.contains("Success : 0"), "{text}");
    assert_eq!(
        fs::read_to_string(output.join("legacy/market/Client.lua")).unwrap(),
        "sentinel"
    );

    // third run with --force: everything is decompiled again
    let out = run_batch(&tools, &[Path::new("-f"), &input, &output]);
    let text = stdout(&out);
    assert!(out.status.success());
    assert!(text.contains("Success : 3"), "{text}");
    assert_ne!(
        fs::read_to_string(output.join("legacy/market/Client.lua")).unwrap(),
        "sentinel",
        "--force must overwrite the existing file"
    );

    // no temporary file or directory may remain anywhere
    for file in files_under(&output) {
        assert!(
            !file.split('/').any(|part| part.ends_with(".tmp")),
            "leftover temporary path: {file}"
        );
    }
}

#[test]
fn plain_source_files_are_copied_verbatim() {
    let tmp = TempDir::new().unwrap();
    let tools = tmp.path().join("tools");
    install_fake_decompiler(&tools);
    let input = tmp.path().join("input");
    let output = tmp.path().join("output");

    // one bytecode file and one plain source file in the same tree
    write(&input.join("legacy/market/Client.lua"));
    let source = b"-- legacy source\nlocal M = {}\nfunction M.run() return 42 end\nreturn M\n";
    fs::create_dir_all(input.join("legacy/util")).unwrap();
    fs::write(input.join("legacy/util/Util.lua"), source).unwrap();

    let out = run_batch(&tools, &[&input, &output]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Found 2 Lua files."), "{text}");
    assert!(
        text.contains("COPIED  legacy/util/Util.lua"),
        "source file must be reported as copied:\n{text}"
    );
    assert!(text.contains("Success : 2"), "{text}");
    assert!(text.contains("Copied  : 1"), "{text}");
    // the source is copied byte for byte, the bytecode is decompiled
    assert_eq!(
        fs::read(output.join("legacy/util/Util.lua")).unwrap(),
        source
    );
    assert_eq!(
        fs::read_to_string(output.join("legacy/market/Client.lua"))
            .unwrap()
            .trim_end(),
        "decompiled"
    );

    // a second run skips the copies as well; nothing is copied again
    let out = run_batch(&tools, &[&input, &output]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Skipped : 2"), "{text}");
    assert!(text.contains("Copied  : 0"), "{text}");
}

#[test]
fn batch_continues_after_failures_and_exits_non_zero() {
    let tmp = TempDir::new().unwrap();
    let tools = tmp.path().join("tools");
    install_fake_decompiler(&tools);
    let input = tmp.path().join("input");
    let output = tmp.path().join("output");
    fixture(&input);
    write(&input.join("legacy/fishing/fail_Sales.lua"));
    write(&input.join("legacy/dragon/fail_Manager.lua"));

    let out = run_batch(&tools, &[&input, &output]);
    let text = stdout(&out);
    assert_eq!(
        out.status.code(),
        Some(1),
        "failures must be non-zero:\n{text}"
    );
    // the batch did not stop at the failing files
    assert!(text.contains("Total   : 5"), "{text}");
    assert!(text.contains("Success : 3"), "{text}");
    assert!(text.contains("Failed  : 2"), "{text}");
    assert!(text.contains("Skipped : 0"), "{text}");
    // failure reasons are reported with the relative path
    assert!(text.contains("Failed files:"), "{text}");
    assert!(text.contains("legacy/fishing/fail_Sales.lua"), "{text}");
    assert!(text.contains("legacy/dragon/fail_Manager.lua"), "{text}");
    assert!(text.contains("stderr: boom"), "{text}");
    // failed inputs must not produce official outputs, nor empty directories
    assert!(!output.join("legacy/fishing/fail_Sales.lua").exists());
    assert!(!output.join("legacy/dragon/fail_Manager.lua").exists());
    assert!(
        !output.join("legacy/dragon").exists(),
        "directories created only for failed files must be pruned"
    );
    // successful siblings were still processed
    assert!(output.join("legacy/market/Client.lua").is_file());
    assert!(output.join("legacy/fishing/World.lua").is_file());
    assert!(output.join("legacy/fishing/PetHelp.LUA").is_file());
    // and no temporary path survives
    for file in files_under(&output) {
        assert!(
            !file.split('/').any(|part| part.ends_with(".tmp")),
            "leftover temporary path: {file}"
        );
    }
}

#[test]
fn output_directory_inside_input_is_not_rescanned() {
    let tmp = TempDir::new().unwrap();
    let tools = tmp.path().join("tools");
    install_fake_decompiler(&tools);
    let input = tmp.path().join("input");
    let output = input.join("decompiled");
    fixture(&input);

    let out = run_batch(&tools, &[&input, &output]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Found 3 Lua files."), "{text}");
    // second run: the outputs inside the input dir are ignored, so the same
    // three files are seen again and skipped
    let out = run_batch(&tools, &[&input, &output]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Found 3 Lua files."), "{text}");
    assert!(text.contains("Skipped : 3"), "{text}");
}

#[test]
fn quiet_mode_only_prints_the_summary() {
    let tmp = TempDir::new().unwrap();
    let tools = tmp.path().join("tools");
    install_fake_decompiler(&tools);
    let input = tmp.path().join("input");
    let output = tmp.path().join("output");
    fixture(&input);

    let out = run_batch(&tools, &[Path::new("--quiet"), &input, &output]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Summary"), "{text}");
    assert!(text.contains("Success : 3"), "{text}");
    assert!(!text.contains("Processing..."), "{text}");
    assert!(!text.contains("LuaJIT Batch Decompiler"), "{text}");
    assert!(!text.contains("[1/3]"), "{text}");
    assert!(!text.contains("Completed."), "{text}");
}

#[test]
fn verbose_mode_prints_the_command_line() {
    let tmp = TempDir::new().unwrap();
    let tools = tmp.path().join("tools");
    install_fake_decompiler(&tools);
    let input = tmp.path().join("input");
    let output = tmp.path().join("output");
    fixture(&input);

    let out = run_batch(&tools, &[Path::new("--verbose"), &input, &output]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}");
    assert!(text.contains("Decompiler path:"), "{text}");
    assert!(text.contains("command: "), "{text}");
    assert!(text.contains("-o "), "{text}");
    assert!(text.contains(" -s"), "{text}");
}

#[test]
fn identical_directories_are_rejected() {
    let tmp = TempDir::new().unwrap();
    let tools = tmp.path().join("tools");
    install_fake_decompiler(&tools);
    let dir = tmp.path().join("same");
    fs::create_dir(&dir).unwrap();

    let out = run_batch(&tools, &[&dir, &dir]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        stderr(&out).contains("must be different"),
        "{}",
        stderr(&out)
    );
}

#[test]
fn missing_input_directory_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let tools = tmp.path().join("tools");
    install_fake_decompiler(&tools);
    let input = tmp.path().join("nope");
    let output = tmp.path().join("out");

    let out = run_batch(&tools, &[&input, &output]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("does not exist"), "{}", stderr(&out));
    assert!(!output.exists(), "output must not be created");
}
