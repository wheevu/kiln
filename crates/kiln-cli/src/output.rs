use crate::args::OutputFormat;
use std::io::Write;

/// Print a result to stdout, formatting according to the output format.
pub fn print_result(
    stdout: &mut impl Write,
    format: OutputFormat,
    value: &impl serde::Serialize,
) -> anyhow::Result<()> {
    match format {
        OutputFormat::Json => {
            serde_json::to_writer_pretty(&mut *stdout, value)?;
            writeln!(stdout)?;
        }
        OutputFormat::Human => {
            writeln!(stdout, "{}", serde_json::to_string_pretty(value)?)?;
        }
    }
    Ok(())
}

/// Print a human-readable summary line.
#[allow(dead_code)]
pub fn print_line(stdout: &mut impl Write, format: OutputFormat, line: &str) -> anyhow::Result<()> {
    match format {
        OutputFormat::Json => {
            let obj = serde_json::json!({ "message": line });
            serde_json::to_writer(&mut *stdout, &obj)?;
            writeln!(stdout)?;
        }
        OutputFormat::Human => {
            writeln!(stdout, "{line}")?;
        }
    }
    Ok(())
}
