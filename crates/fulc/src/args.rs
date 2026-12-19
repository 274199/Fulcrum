//! Argument parsing shared by the headless developer binary and the future `fulc` entrypoint.

use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Args {
    pub config: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub help: bool,
    pub version: bool,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ArgsError {
    #[error("argument requires a non-empty value: {0}")]
    MissingValue(&'static str),

    #[error("unexpected argument: {0}")]
    UnexpectedArgument(String),

    #[error("unexpected positional argument: {0}")]
    UnexpectedPositional(String),
}

pub fn usage(bin_name: &str) -> String {
    format!(
        "Usage: {bin_name} [--config <path>] [--cwd <dir>]\n\
         \n\
         Options:\n\
         \x20 --config <path>  Config file to load (overrides project and user config)\n\
         \x20 --cwd <dir>      Project root directory (defaults to the current directory)\n\
         \x20 -h, --help       Show this help\n\
         \x20 -V, --version    Show the version"
    )
}

/// Parses arguments excluding the program name.
pub fn parse_args<I, S>(args: I) -> Result<Args, ArgsError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut parsed = Args::default();
    let mut iter = args.into_iter().map(|arg| arg.as_ref().to_owned());

    while let Some(argument) = iter.next() {
        match argument.as_str() {
            "-h" | "--help" => parsed.help = true,
            "-V" | "--version" => parsed.version = true,
            "--config" => {
                let value = iter
                    .next()
                    .filter(|value| !value.is_empty())
                    .ok_or(ArgsError::MissingValue("--config"))?;
                parsed.config = Some(PathBuf::from(value));
            }
            "--cwd" => {
                let value = iter
                    .next()
                    .filter(|value| !value.is_empty())
                    .ok_or(ArgsError::MissingValue("--cwd"))?;
                parsed.cwd = Some(PathBuf::from(value));
            }
            other => {
                if let Some(value) = other.strip_prefix("--config=") {
                    if value.is_empty() {
                        return Err(ArgsError::MissingValue("--config"));
                    }
                    parsed.config = Some(PathBuf::from(value));
                } else if let Some(value) = other.strip_prefix("--cwd=") {
                    if value.is_empty() {
                        return Err(ArgsError::MissingValue("--cwd"));
                    }
                    parsed.cwd = Some(PathBuf::from(value));
                } else if other.starts_with('-') {
                    return Err(ArgsError::UnexpectedArgument(other.to_owned()));
                } else {
                    return Err(ArgsError::UnexpectedPositional(other.to_owned()));
                }
            }
        }
    }

    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_space_and_equals_forms() {
        let parsed = parse_args([
            "--config",
            "custom.toml",
            "--cwd=work dir",
            "--help",
            "--version",
        ])
        .expect("valid arguments");
        assert_eq!(parsed.config, Some(PathBuf::from("custom.toml")));
        assert_eq!(parsed.cwd, Some(PathBuf::from("work dir")));
        assert!(parsed.help);
        assert!(parsed.version);
    }

    #[test]
    fn defaults_to_empty_options() {
        let parsed = parse_args(Vec::<&str>::new()).expect("no arguments");
        assert_eq!(parsed, Args::default());
    }

    #[test]
    fn rejects_missing_or_empty_values() {
        assert_eq!(
            parse_args(["--config"]),
            Err(ArgsError::MissingValue("--config"))
        );
        assert_eq!(
            parse_args(["--cwd="]),
            Err(ArgsError::MissingValue("--cwd"))
        );
    }

    #[test]
    fn rejects_unknown_arguments() {
        assert_eq!(
            parse_args(["--unknown"]),
            Err(ArgsError::UnexpectedArgument("--unknown".to_owned()))
        );
        assert_eq!(
            parse_args(["task"]),
            Err(ArgsError::UnexpectedPositional("task".to_owned()))
        );
    }
}
