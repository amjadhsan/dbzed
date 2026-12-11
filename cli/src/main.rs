mod database;
mod mysql;
mod store;

use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    process::ExitCode,
};

use database::{DISPLAY_ROW_LIMIT, DatabaseSession, render_results};
use mysql::MysqlSession;
use store::{Password, Profile, Store, Transport, absolute_path, parse_port, valid_name};

const USAGE: &str = "Usage: dbzed <command>

  add-connection       Create and select a MySQL connection
  switch-connection    Select a saved connection for this worktree
  inspect-schema       List tables and views or inspect their columns
  run-selection        Run the SQL in ZED_SELECTED_TEXT
  run-worksheet        Run the saved SQL file at ZED_FILE
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let mut message = String::new();
            for character in error.chars() {
                if character.is_control() {
                    message.extend(character.escape_default());
                } else {
                    message.push(character);
                }
            }
            eprintln!("dbzed: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut arguments = env::args().skip(1);
    let command = arguments.next();
    if arguments.next().is_some() {
        return Err("Expected one command. Run dbzed --help.".into());
    }
    let command = match command.as_deref() {
        None | Some("--help" | "-h") => {
            print!("{USAGE}");
            return Ok(());
        }
        Some("--version" | "-V") => {
            println!("dbzed {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some(
            command @ ("add-connection" | "switch-connection" | "inspect-schema" | "run-selection"
            | "run-worksheet"),
        ) => command,
        Some(_) => return Err("Unknown command. Run dbzed --help.".into()),
    };
    // Read and validate the source before prompting for a connection.
    let sql = match command {
        "run-selection" => Some(selected_sql()?),
        "run-worksheet" => Some(worksheet_sql()?),
        _ => None,
    };
    let store = Store::open()?;
    match command {
        "add-connection" => {
            add_connection(&store)?;
        }
        "switch-connection" => {
            choose_connection(&store)?;
        }
        _ => {
            let profile = match store.active_name()? {
                Some(name) => store.load_profile(&name)?,
                None => choose_connection(&store)?,
            };
            let password = Password::load(&profile)?;
            let mut session: Box<dyn DatabaseSession> =
                Box::new(MysqlSession::connect(&profile, &password)?);
            drop(password);
            println!(
                "Connection: {} · Database: {}",
                profile.name, profile.database
            );
            if let Some(sql) = sql {
                render_results(&mut io::stdout().lock(), |emit| {
                    session.execute(&sql, DISPLAY_ROW_LIMIT, emit)
                })?;
            } else {
                inspect_schema(&mut *session)?;
            }
        }
    }
    Ok(())
}

fn selected_sql() -> Result<String, String> {
    let sql = env::var("ZED_SELECTED_TEXT").map_err(|error| match error {
        env::VarError::NotPresent => "Select SQL in Zed first.".to_owned(),
        env::VarError::NotUnicode(_) => "The SQL selection must be valid UTF-8.".to_owned(),
    })?;
    if sql.trim().is_empty() {
        return Err("Select SQL in Zed first.".into());
    }
    Ok(sql)
}

fn worksheet_sql() -> Result<String, String> {
    let path = env::var_os("ZED_FILE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .ok_or("Open a saved SQL worksheet first.")?;
    let is_sql = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("sql") || extension.eq_ignore_ascii_case("dbsql")
        });
    if !is_sql {
        return Err("Open a saved .sql or .dbsql worksheet first.".into());
    }
    let sql =
        fs::read_to_string(&path).map_err(|error| format!("Read {}: {error}", path.display()))?;
    let sql = sql.strip_prefix('\u{feff}').unwrap_or(&sql);
    if sql.trim().is_empty() {
        return Err("The saved worksheet is empty.".into());
    }
    Ok(sql.to_owned())
}

fn add_connection(store: &Store) -> Result<Profile, String> {
    let name = prompt("Profile name", None)?;
    if !valid_name(&name) {
        return Err(
            "Use 1–48 lowercase letters, digits, hyphens or underscores for the profile name."
                .into(),
        );
    }
    if store.profile_names()?.contains(&name) {
        return Err(format!("A profile named {name} already exists."));
    }
    let mode = prompt("Transport (tls, loopback, socket)", Some("tls"))?;
    let (host, port, transport) = match mode.as_str() {
        "tls" => (
            prompt("MySQL hostname", None)?,
            parse_port(&prompt("Port", Some("3306"))?)?,
            Transport::VerifiedTls(absolute_path(&prompt("CA certificate path", None)?)?),
        ),
        "loopback" => {
            let host = prompt("Loopback address", Some("127.0.0.1"))?;
            if !matches!(host.as_str(), "127.0.0.1" | "::1") {
                return Err("Use 127.0.0.1 or ::1 for a loopback connection.".into());
            }
            (
                host,
                parse_port(&prompt("Port", Some("3306"))?)?,
                Transport::Loopback,
            )
        }
        "socket" => (
            "localhost".to_owned(),
            3306,
            Transport::Socket(absolute_path(&prompt(
                "MySQL socket path",
                Some("/tmp/mysql.sock"),
            )?)?),
        ),
        _ => return Err("Choose tls, loopback or socket.".into()),
    };
    let profile = Profile {
        name,
        host,
        port,
        user: prompt("MySQL username", None)?,
        database: prompt("Database", None)?,
        transport,
        credential: None,
    };
    let password = Password::prompt()?;
    // Verify credentials before writing a profile or changing the active connection.
    drop(MysqlSession::connect(&profile, &password)?);
    let name = profile.name.clone();
    store.add_profile(profile, &password)?;
    store.set_active(&name)?;
    println!("Added and selected {name}.");
    store.load_profile(&name)
}

fn choose_connection(store: &Store) -> Result<Profile, String> {
    let names = store.profile_names()?;
    if names.is_empty() {
        println!("No saved connections. Create a MySQL connection.");
        return add_connection(store);
    }
    println!("Saved connections:");
    for name in &names {
        println!("  {name}");
    }
    let name = prompt("Connection name", None)?;
    let profile = store.load_profile(&name)?;
    store.set_active(&name)?;
    println!("Selected {} · {}", profile.name, profile.database);
    Ok(profile)
}

fn inspect_schema(session: &mut dyn DatabaseSession) -> Result<(), String> {
    render_results(&mut io::stdout().lock(), |emit| {
        session.inspect_schema(None, DISPLAY_ROW_LIMIT, emit)
    })?;
    if io::stdin().is_terminal() {
        loop {
            let table = prompt_line("Table or view name (Enter to finish)")?;
            if table.is_empty() {
                break;
            }
            render_results(&mut io::stdout().lock(), |emit| {
                session.inspect_schema(Some(&table), DISPLAY_ROW_LIMIT, emit)
            })?;
        }
    }
    Ok(())
}

fn prompt(label: &str, default: Option<&str>) -> Result<String, String> {
    let label = match default {
        Some(default) => format!("{label} [{default}]"),
        None => label.to_owned(),
    };
    let value = prompt_line(&label)?;
    if value.is_empty() {
        return default
            .map(str::to_owned)
            .ok_or_else(|| format!("{label} is required."));
    }
    Ok(value)
}

fn prompt_line(label: &str) -> Result<String, String> {
    let stdin = io::stdin();
    if !stdin.is_terminal() {
        return Err("Open a Zed task terminal for interactive input.".into());
    }
    print!("{label}: ");
    io::stdout().flush().map_err(|error| error.to_string())?;
    let mut input = String::new();
    let count = stdin
        .read_line(&mut input)
        .map_err(|error| error.to_string())?;
    if count == 0 {
        return Err("Input closed.".into());
    }
    let input = input.trim_end_matches(['\r', '\n']);
    if input.chars().any(char::is_control) {
        return Err("Input contains a control character.".into());
    }
    Ok(input.to_owned())
}
