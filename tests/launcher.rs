//! The sh launcher's platform resolution. `bin/kanban-mcp` is sourced with the `KANBAN_MCP_NO_MAIN` hook and a stubbed
//! `uname`, so `release_target`/`release_archive` can be exercised without fetching, unpacking, building, or exec'ing
//! anything. Windows users are promised no Rust toolchain, so git-bash / MSYS2 / Cygwin must resolve the same
//! x86_64-pc-windows-msvc zip the .cmd/.ps1 shims install rather than falling through to cargo — these pin that.
#![cfg(unix)]

use std::{
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

fn launcher() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("bin/kanban-mcp")
}

/// A temp dir holding an executable `uname` stub that answers `-s`/`-m` from `$STUB_SYS`/`$STUB_MACHINE`. The returned
/// `TempDir` owns the directory; keep it alive for as long as the stub must stay on `PATH`.
fn uname_stub() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let stub = dir.path().join("uname");
    std::fs::write(
        &stub,
        "#!/bin/sh\ncase \"$1\" in\n-s) echo \"$STUB_SYS\" ;;\n-m) echo \"$STUB_MACHINE\" ;;\n*) echo \"$STUB_SYS\" ;;\nesac\n",
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
    dir
}

/// Source the launcher under the `KANBAN_MCP_NO_MAIN` hook with `uname` reporting (sys, machine), run `snippet` (e.g.
/// `release_target`), and return its trimmed stdout plus whether it exited zero. The stub dir is prepended to `PATH` so
/// the sourced script sees it in place of the real uname; the launcher runs `set -eu`, so a failing final command
/// (`release_target` with no published binary) surfaces as `success() == false` with empty stdout.
fn run(sys: &str, machine: &str, snippet: &str) -> (String, bool) {
    let stub = uname_stub();
    let path = format!("{}:{}", stub.path().display(), std::env::var("PATH").unwrap());
    let out = Command::new("sh")
        .args(["-c", &format!(". \"$1\"; {snippet}"), "_", launcher().to_str().unwrap()])
        .env("KANBAN_MCP_NO_MAIN", "1")
        .env("CLAUDE_PLUGIN_ROOT", env!("CARGO_MANIFEST_DIR"))
        .env("PATH", path)
        .env("STUB_SYS", sys)
        .env("STUB_MACHINE", machine)
        .output()
        .unwrap();
    (String::from_utf8(out.stdout).unwrap().trim().to_owned(), out.status.success())
}

#[test]
fn git_bash_flavours_resolve_the_windows_msvc_target() {
    for sys in ["MINGW64_NT-10.0", "MSYS_NT-10.0", "CYGWIN_NT-10.0"] {
        let (out, ok) = run(sys, "x86_64", "release_target");
        assert!(ok, "{sys}/x86_64 must resolve a prebuilt target, not fall through to cargo");
        assert_eq!(out, "x86_64-pc-windows-msvc", "{sys}/x86_64 must pin the published Windows triple");
    }
}

#[test]
fn existing_platforms_still_resolve() {
    let cases = [
        ("Linux", "x86_64", "x86_64-unknown-linux-musl"),
        ("Darwin", "arm64", "aarch64-apple-darwin"),
    ];
    for (sys, machine, want) in cases {
        let (out, ok) = run(sys, machine, "release_target");
        assert!(ok, "{sys}/{machine} must still resolve");
        assert_eq!(out, want, "{sys}/{machine} target regressed");
    }
}

#[test]
fn unsupported_windows_arch_falls_through_to_cargo() {
    // Only x86_64 is published for Windows; an arm64 git-bash has no artefact and must fail so ensure_binary
    // reaches build_from_source, exactly as the .ps1 shim does.
    let (out, ok) = run("MINGW64_NT-10.0", "aarch64", "release_target");
    assert!(!ok, "an unpublished Windows arch must make release_target fail");
    assert_eq!(out, "", "a failing release_target must print nothing");
}

#[test]
fn windows_installs_the_exe_path_the_shim_uses() {
    // The Windows zip ships claude-kanban.exe and bin/kanban-mcp.ps1 installs target/release/claude-kanban.exe. The
    // sh launcher must converge on that same file: under git-bash both launchers can run on one machine, and an
    // extensionless name here would have each materialise its own copy and re-download over the other forever.
    let (bin, ok) = run("MINGW64_NT-10.0", "x86_64", "echo \"$bin\"");
    assert!(ok, "the launcher must resolve $bin on Windows");
    assert!(
        bin.ends_with("/target/release/claude-kanban.exe"),
        "Windows must install the .exe the shim installs, got {bin}"
    );

    let (bin, ok) = run("Linux", "x86_64", "echo \"$bin\"");
    assert!(ok, "the launcher must resolve $bin on Linux");
    // A path ending in the extensionless name cannot also end in .exe, so this alone pins the non-Windows install.
    assert!(
        bin.ends_with("/target/release/claude-kanban"),
        "non-Windows must keep the extensionless binary, got {bin}"
    );
}

#[test]
fn release_archive_is_zip_on_windows_and_tarball_elsewhere() {
    let (zip, ok) = run("Linux", "x86_64", "release_archive x86_64-pc-windows-msvc");
    assert!(ok, "release_archive must succeed for a windows target");
    assert_eq!(
        zip, "claude-kanban-x86_64-pc-windows-msvc.zip",
        "release.yml attaches a .zip on Windows"
    );

    let (tar, ok) = run("Linux", "x86_64", "release_archive x86_64-unknown-linux-musl");
    assert!(ok, "release_archive must succeed for a non-windows target");
    assert_eq!(
        tar, "claude-kanban-x86_64-unknown-linux-musl.tar.gz",
        "release.yml attaches a .tar.gz elsewhere"
    );
}

#[test]
fn release_checksum_is_named_after_the_archive_stem() {
    // upload-rust-binary-action publishes claude-kanban-<target>.sha256 — the archive extension is *not* part of the
    // name. Requesting <archive>.sha256 instead 404s, which failed the fetch and dropped every install onto the cargo
    // fallback on every platform. v1.2.0 and v2.0.0 are already published under these names and cannot be renamed, so
    // this is the side that is pinned.
    let cases = [
        ("x86_64-unknown-linux-musl", "claude-kanban-x86_64-unknown-linux-musl.sha256"),
        ("aarch64-apple-darwin", "claude-kanban-aarch64-apple-darwin.sha256"),
        ("x86_64-pc-windows-msvc", "claude-kanban-x86_64-pc-windows-msvc.sha256"),
    ];
    for (target, want) in cases {
        let (out, ok) = run("Linux", "x86_64", &format!("release_checksum {target}"));
        assert!(ok, "release_checksum must succeed for {target}");
        assert_eq!(out, want, "{target} checksum name must match the published asset");
        assert!(
            !out.contains(".tar.gz") && !out.contains(".zip"),
            "the archive extension must not appear in {out}"
        );
    }
}

/// Source the launcher with explicit env overrides (clearing `CLAUDE_PLUGIN_ROOT`, `PLUGIN_ROOT`, and `PLUGIN_DATA` unless set).
fn run_with_env(extra_env: &[(&str, &str)], snippet: &str) -> (String, bool) {
    let stub = uname_stub();
    let path = format!("{}:{}", stub.path().display(), std::env::var("PATH").unwrap());
    let mut cmd = Command::new("sh");
    cmd.args(["-c", &format!(". \"$1\"; {snippet}"), "_", launcher().to_str().unwrap()])
        .env_remove("CLAUDE_PLUGIN_ROOT")
        .env_remove("PLUGIN_ROOT")
        .env_remove("PLUGIN_DATA")
        .env("KANBAN_MCP_NO_MAIN", "1")
        .env("PATH", path)
        .env("STUB_SYS", "Linux")
        .env("STUB_MACHINE", "x86_64")
        .envs(extra_env.iter().copied());
    let out = cmd.output().unwrap();
    (String::from_utf8(out.stdout).unwrap().trim().to_owned(), out.status.success())
}

#[test]
fn plugin_root_and_antigravity_manifests_resolve_version() {
    let dir = tempfile::tempdir().unwrap();
    let agy_dir = dir.path().join(".antigravity-plugin");
    std::fs::create_dir_all(&agy_dir).unwrap();
    std::fs::write(agy_dir.join("plugin.json"), r#"{"name":"kanban","version":"9.8.7"}"#).unwrap();

    let root_str = dir.path().to_str().unwrap();
    let (out, ok) = run_with_env(&[("PLUGIN_ROOT", root_str)], "plugin_version");
    assert!(ok, "plugin_version must succeed from .antigravity-plugin/plugin.json");
    assert_eq!(out, "9.8.7");

    // Packaged Antigravity bundles promote .antigravity-plugin/plugin.json to root plugin.json.
    std::fs::remove_dir_all(&agy_dir).unwrap();
    std::fs::write(dir.path().join("plugin.json"), r#"{"name":"kanban","version":"4.5.6"}"#).unwrap();
    let (out, ok) = run_with_env(&[("PLUGIN_ROOT", root_str)], "plugin_version");
    assert!(ok, "plugin_version must fall back to root plugin.json");
    assert_eq!(out, "4.5.6");
}

#[test]
fn read_only_plugin_root_falls_back_to_plugin_data_and_cache() {
    let ro_root = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let cache_dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(ro_root.path(), std::fs::Permissions::from_mode(0o555)).unwrap();

    let ro_str = ro_root.path().to_str().unwrap();
    let data_str = data_dir.path().to_str().unwrap();
    let cache_str = cache_dir.path().to_str().unwrap();

    let (bin_with_data, ok) = run_with_env(&[("PLUGIN_ROOT", ro_str), ("PLUGIN_DATA", data_str)], "echo \"$bin\"");
    let (bin_with_cache, ok2) = run_with_env(&[("PLUGIN_ROOT", ro_str), ("XDG_CACHE_HOME", cache_str)], "echo \"$bin\"");

    // Restore write permission so TempDir cleanup always succeeds.
    std::fs::set_permissions(ro_root.path(), std::fs::Permissions::from_mode(0o755)).unwrap();

    assert!(ok, "launcher must resolve $bin with PLUGIN_DATA when PLUGIN_ROOT is read-only");
    assert_eq!(bin_with_data, format!("{data_str}/claude-kanban"));
    assert!(ok2, "launcher must fall back to XDG_CACHE_HOME when PLUGIN_DATA is unset");
    assert_eq!(bin_with_cache, format!("{cache_str}/claude-kanban/claude-kanban"));
}
