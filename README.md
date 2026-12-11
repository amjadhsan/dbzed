# DBZed

DBZed runs MySQL queries and inspects schemas from Zed’s integrated terminal. It consists of a Zed language extension for `.dbsql` worksheets and a Rust client. Version 0.1.0 targets macOS and uses macOS Keychain for MySQL passwords.

## Install

1. Install Rust with Cargo, the Xcode Command Line Tools, and the Oracle MySQL 8.x client library for your Mac’s architecture.
2. From this repository, install the companion executable. If MySQL is installed outside `/usr/local/mysql`, put its `mysql_config` on your `PATH` or set `MYSQL_CONFIG` to its absolute path.

   ```sh
   cargo install --path cli --locked
   dbzed --version
   ```

3. Make sure Zed’s terminal can find `dbzed`. Cargo normally installs it into `~/.cargo/bin`. Add that directory to your login shell’s `PATH` if necessary.
4. In Zed, run **zed: install dev extension** and choose the `zed-extension` directory. The first install downloads the pinned SQL Tree-sitter grammar and the WASI SDK.

For ordinary `.sql` files, merge the entries from [examples/tasks.json](examples/tasks.json) into your project’s `.zed/tasks.json`. These tasks can also be used on their own with Zed’s standard SQL language support.

## Run your first query

1. Open [examples/smoke.dbsql](examples/smoke.dbsql) in Zed. Run **task: spawn**, then **DBZed: Add connection**.
2. Enter a profile name, MySQL username and database. Choose `tls` with a CA file for a verified TCP connection, `socket` for a Unix socket, or `loopback` for local TCP without TLS. Enter the password at the hidden prompt. DBZed tests the connection before saving the profile and making it active.
3. Select `SELECT 1 AS connected;` and spawn **DBZed: Run selection**. The terminal shows the active profile, database, output and elapsed time. **DBZed: Run saved worksheet** saves the current file and executes the complete file.
4. Use **DBZed: Switch connection** to choose another profile for the current worktree. **DBZed: Inspect schema** lists tables and views. Enter a table or view name to see its columns, types and nullability.

Connection settings and worktree choices live in `~/Library/Application Support/DBZed`. Set `DBZED_CONFIG_DIR` to an absolute path to use an alternate location. Passwords are stored in Keychain. Open the task picker for each new selection so Zed reads the current selection.

## Query behavior

A run can contain multiple server-side SQL statements. They share one MySQL session for the duration of the task, including a transaction started by the worksheet. Each new run opens a fresh connection. MySQL client directives such as `DELIMITER` are outside the worksheet format.

The output reports completed results before a failure and displays up to 500 rows per result set. Use Ctrl-C to interrupt the terminal task. MySQL determines which statements and transactions took effect, and the client never automatically resubmits them.

## Development

```sh
cargo test --manifest-path cli/Cargo.toml
cargo clippy --manifest-path cli/Cargo.toml --all-targets -- -D warnings
```

The Zed tasks pass editor context via environment variables. The CLI handles profile selection and output. The database session interface handles query and schema result events, with MySQL connection and protocol code in its own module.
