use std::io::{self, Write};
use std::time::Instant;

pub const DISPLAY_ROW_LIMIT: u64 = 500;
const DISPLAY_CELL_LIMIT: usize = 120;

#[derive(Debug)]
pub enum Cell {
    Null,
    Text(String),
}

pub enum ResultEvent {
    Columns(Vec<String>),
    Row(Vec<Cell>),
    RowsComplete { row_count: u64 },
    CommandComplete { affected_rows: u64 },
}

pub trait DatabaseSession {
    fn execute(
        &mut self,
        sql: &str,
        display_row_limit: u64,
        emit: &mut dyn FnMut(ResultEvent) -> io::Result<()>,
    ) -> Result<(), String>;

    fn inspect_schema(
        &mut self,
        table: Option<&str>,
        display_row_limit: u64,
        emit: &mut dyn FnMut(ResultEvent) -> io::Result<()>,
    ) -> Result<(), String>;
}

pub fn render_results(
    output: &mut impl Write,
    execute: impl FnOnce(&mut dyn FnMut(ResultEvent) -> io::Result<()>) -> Result<(), String>,
) -> Result<(), String> {
    let start = Instant::now();
    let mut completed_results = 0;
    let result = execute(&mut |event| {
        match event {
            ResultEvent::Columns(columns) => {
                write_row(output, columns.iter().map(|name| printable(name)))?
            }
            ResultEvent::Row(cells) => write_row(
                output,
                cells.iter().map(|cell| match cell {
                    Cell::Null => "NULL".to_owned(),
                    Cell::Text(text) if text.is_empty() => "\"\"".to_owned(),
                    Cell::Text(text) if text == "NULL" => "\"NULL\"".to_owned(),
                    Cell::Text(text) => printable(text),
                }),
            )?,
            ResultEvent::RowsComplete { row_count } => {
                if row_count > DISPLAY_ROW_LIMIT {
                    writeln!(output, "… showing {DISPLAY_ROW_LIMIT} of {row_count} rows")?;
                } else {
                    writeln!(output, "({row_count} rows)")?;
                }
                completed_results += 1;
            }
            ResultEvent::CommandComplete { affected_rows } => {
                writeln!(output, "({affected_rows} rows affected)")?;
                completed_results += 1;
            }
        }
        output.flush()
    });

    if let Err(error) = result {
        return Err(format!(
            "Stopped after {completed_results} completed results ({:.2?}). {error}",
            start.elapsed()
        ));
    }
    writeln!(output, "Completed in {:.2?}", start.elapsed()).map_err(|error| error.to_string())
}

fn write_row(output: &mut impl Write, cells: impl Iterator<Item = String>) -> io::Result<()> {
    write!(output, "|")?;
    for cell in cells {
        write!(output, " {cell} |")?;
    }
    writeln!(output)
}

pub fn printable(text: &str) -> String {
    let mut rendered = String::new();
    for (index, character) in text.chars().enumerate() {
        if index == DISPLAY_CELL_LIMIT {
            rendered.push('…');
            break;
        }
        match character {
            '|' => rendered.push_str("\\|"),
            '\\' => rendered.push_str("\\\\"),
            character if character.is_control() => rendered.extend(character.escape_default()),
            character => rendered.push(character),
        }
    }
    rendered
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_multiple_results_and_escapes_terminal_control_characters() {
        let mut output = Vec::new();
        render_results(&mut output, |emit| {
            let events = [
                ResultEvent::CommandComplete { affected_rows: 2 },
                ResultEvent::Columns(vec!["Value".into(), "Note".into()]),
                ResultEvent::Row(vec![Cell::Null, Cell::Text("東京|\n\x1b".into())]),
                ResultEvent::RowsComplete { row_count: 501 },
                ResultEvent::Columns(vec!["Empty result".into()]),
                ResultEvent::RowsComplete { row_count: 0 },
            ];
            for event in events {
                emit(event).map_err(|error| error.to_string())?;
            }
            Ok(())
        })
        .unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(
            output
                .starts_with("(2 rows affected)\n| Value | Note |\n| NULL | 東京\\|\\n\\u{1b} |\n")
        );
        assert!(output.contains("showing 500 of 501 rows\n| Empty result |\n(0 rows)"));
    }

    #[test]
    fn retains_completed_results_when_execution_stops() {
        let mut output = Vec::new();
        let error = render_results(&mut output, |emit| {
            emit(ResultEvent::CommandComplete { affected_rows: 1 }).unwrap();
            emit(ResultEvent::Columns(vec!["Pending result".into()])).unwrap();
            Err("Disconnected.".into())
        })
        .unwrap_err();
        assert!(error.starts_with("Stopped after 1 completed results"));
        assert!(error.ends_with("Disconnected."));
        assert!(
            String::from_utf8(output)
                .unwrap()
                .contains("(1 rows affected)")
        );
    }
}
