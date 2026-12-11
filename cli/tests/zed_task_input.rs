use std::process::{Command, Output};

fn dbzed() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_dbzed"));
    command
        .env_remove("ZED_SELECTED_TEXT")
        .env_remove("ZED_FILE")
        .env("HOME", "");
    command
}

fn verify_error(output: Output, expected: &str) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(String::from_utf8(output.stderr).unwrap().trim(), expected);
}

#[test]
fn empty_selection_does_not_fall_back_to_the_open_worksheet() {
    let output = dbzed()
        .arg("run-selection")
        .env("ZED_SELECTED_TEXT", " \t\n")
        .env("ZED_FILE", "existing.dbsql")
        .output()
        .unwrap();
    verify_error(output, "dbzed: Select SQL in Zed first.");
}

#[test]
fn worksheet_task_rejects_non_sql_files() {
    let output = dbzed()
        .arg("run-worksheet")
        .env("ZED_SELECTED_TEXT", "SELECT 1")
        .env("ZED_FILE", "notes.md")
        .output()
        .unwrap();
    verify_error(
        output,
        "dbzed: Open a saved .sql or .dbsql worksheet first.",
    );
}
