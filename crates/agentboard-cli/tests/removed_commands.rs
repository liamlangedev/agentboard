mod common;
use common::Scratch;

#[test]
fn removed_commands_are_unknown() {
    let scratch = Scratch::new("removed-commands", "");
    for command in ["recipe", "source"] {
        let output = scratch.detached(&[command]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("unrecognized subcommand"));
    }
}

#[test]
fn doctor_reports_leftover_directories_without_removing_them() {
    let scratch = Scratch::new("leftover-data", "");
    let data = scratch.path().join("data");
    for name in ["evidence", "recipe-runs", "recipes"] {
        let dir = data.join(name);
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("nested/file"), b"hello").unwrap();
    }
    let output = scratch.detached(&["doctor"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    for name in ["evidence", "recipe-runs", "recipes"] {
        let dir = data.join(name);
        assert!(stdout.contains(&format!("leftover recipe data: {}, 5 bytes; safe to delete by hand", dir.display())), "{stdout}");
        assert_eq!(std::fs::read(dir.join("nested/file")).unwrap(), b"hello");
    }
}
