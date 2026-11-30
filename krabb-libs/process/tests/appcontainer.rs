//! Windows confinement, checked with real commands in each mode.

#![cfg(windows)]

use std::path::{Path, PathBuf};

use krabb_process::Confinement;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("krabb-ac-{name}-{}", std::process::id()));

        let _ = std::fs::remove_dir_all(&path);

        std::fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Whether `cmd /C SCRIPT` succeeds in CONFINEMENT, started in ROOT.
fn runs(confinement: &Confinement, root: &Path, script: &str) -> bool {
    // SAFETY: tests in this file set only this variable, to the helper Cargo built for them.
    unsafe { std::env::set_var("KRABB_CONFINE_EXE", env!("CARGO_BIN_EXE_krabb-confine")) };

    let mut command = confinement.command("cmd.exe");

    command.args(["/C", script]).current_dir(root).output().unwrap().status.success()
}

#[test]
fn a_folder_command_reaches_only_its_folder_and_never_a_hidden_one() {
    let root = Folder::new("root");
    let outside = Folder::new("outside");
    let hidden = root.0.join("secret");

    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(hidden.join("key"), "kept").unwrap();
    std::fs::write(outside.0.join("note"), "kept").unwrap();

    let confinement =
        Confinement::new(std::slice::from_ref(&root.0), std::slice::from_ref(&hidden)).unwrap();

    assert!(runs(&confinement, &root.0, "echo made> made.txt"));
    assert!(runs(&confinement, &root.0, "type made.txt"));
    assert!(!runs(
        &confinement,
        &root.0,
        &format!("type \"{}\"", outside.0.join("note").display())
    ));
    assert!(!runs(
        &confinement,
        &root.0,
        &format!("echo x> \"{}\"", outside.0.join("planted").display())
    ));
    assert!(!runs(&confinement, &root.0, &format!("type \"{}\"", hidden.join("key").display())));
    assert!(!outside.0.join("planted").exists());
}

#[test]
fn a_home_command_reads_widely_writes_its_folder_and_never_a_hidden_one() {
    let root = Folder::new("home-root");
    let home = Folder::new("home");
    let hidden = home.0.join("krabb");

    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(hidden.join("credentials"), "kept").unwrap();
    std::fs::write(home.0.join("notes"), "public").unwrap();

    let roots = [root.0.clone(), home.0.clone()];
    let confinement = Confinement::new(&roots, std::slice::from_ref(&hidden)).unwrap();

    assert!(runs(&confinement, &root.0, "echo made> made.txt"));
    assert!(runs(&confinement, &root.0, &format!("type \"{}\"", home.0.join("notes").display())));
    assert!(!runs(
        &confinement,
        &root.0,
        &format!("echo x> \"{}\"", home.0.join("planted").display())
    ));
    assert!(!runs(
        &confinement,
        &root.0,
        &format!("type \"{}\"", hidden.join("credentials").display())
    ));
    assert!(!home.0.join("planted").exists());
}
