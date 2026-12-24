//! A bare file name means the current folder. This test has a program of its own, because it
//! changes that folder.

use std::fs;

#[test]
fn a_bare_file_name_is_saved_and_recovered_in_the_current_folder() {
    let root = std::env::temp_dir().join(format!("krabb-file-relative-{}", std::process::id()));

    let _ = fs::remove_dir_all(&root);

    fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();

    krabb_file::save("state.toml", "one").unwrap();
    krabb_file::save("state.toml", "two").unwrap();

    let names = || {
        let entries = fs::read_dir(".").unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());

        names.collect::<Vec<_>>()
    };

    assert_eq!(fs::read_to_string("state.toml").unwrap(), "two");
    assert_eq!(names(), ["state.toml"]);

    // What a save leaves behind when Krabb is stopped after it put the old file aside.
    fs::rename("state.toml", ".state.toml.backup-1").unwrap();

    let journal = r#"{"path":"state.toml","temporary":".state.toml.tmp-1","backup":".state.toml.backup-1","phase":"backed_up"}"#;

    fs::write(".state.toml.txn-1", journal).unwrap();

    krabb_file::recover("state.toml").unwrap();

    assert_eq!(fs::read_to_string("state.toml").unwrap(), "two");
    assert_eq!(names(), ["state.toml"]);

    std::env::set_current_dir(std::env::temp_dir()).unwrap();
    fs::remove_dir_all(&root).unwrap();
}
