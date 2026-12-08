//! `discuss config`: show the effective settings and edit the config files.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Value};

use crate::cli::{ConfigAction, ConfigArgs};
use crate::config::{
    self, CONFIG_FILE_NAME, Config, ConfigKey, ConfigReport, ConfigSource, LayerStatus, REDACTED,
};
use crate::{DiscussError, Result};

/// What a config command prints. Both parts go to stderr, `text` first,
/// because stdout is reserved for JSON events.
#[derive(Debug, Default, Eq, PartialEq)]
pub struct ConfigOutput {
    /// The report or the confirmation.
    pub text: String,
    /// `note:` and `warning:` lines.
    pub notes: String,
}

/// The files and environment a config command works on.
pub struct ConfigPaths {
    pub user: Option<PathBuf>,
    /// The project config file, as an absolute path.
    pub project: PathBuf,
    pub env: Vec<(String, String)>,
}

impl ConfigPaths {
    pub fn from_process() -> Self {
        Self {
            user: config::user_config_path(),
            project: std::env::current_dir()
                .map(|dir| dir.join(CONFIG_FILE_NAME))
                .unwrap_or_else(|_| config::project_config_path()),
            env: std::env::vars().collect(),
        }
    }

    fn report(&self) -> ConfigReport {
        Config::inspect_with_sources(self.user.as_deref(), &self.project, self.env.clone())
    }
}

/// Runs `discuss config` against the real home directory, current directory and environment.
pub fn run(args: ConfigArgs) -> Result<()> {
    let result = run_with(args.action, &ConfigPaths::from_process());
    let output = match result {
        Ok(output) => output,
        Err((output, error)) => {
            print_output(&output);
            return Err(error);
        }
    };
    print_output(&output);
    Ok(())
}

fn print_output(output: &ConfigOutput) {
    eprint!("{}{}", output.text, output.notes);
}

/// Runs one config command. On failure it still returns what was printed
/// before the error, so `discuss config` can show its report and exit 2.
pub fn run_with(
    action: Option<ConfigAction>,
    paths: &ConfigPaths,
) -> std::result::Result<ConfigOutput, (ConfigOutput, DiscussError)> {
    match action {
        None => {
            let report = paths.report();
            let output = ConfigOutput {
                text: render_report(&report),
                notes: String::new(),
            };
            if report.problems.is_empty() {
                Ok(output)
            } else {
                Err((output, problems_error(&report.problems)))
            }
        }
        Some(ConfigAction::Set {
            project,
            field,
            value,
        }) => set(paths, project, &field, &value).map_err(|error| (ConfigOutput::default(), error)),
        Some(ConfigAction::Unset { project, field }) => {
            unset(paths, project, &field).map_err(|error| (ConfigOutput::default(), error))
        }
    }
}

fn problems_error(problems: &[String]) -> DiscussError {
    DiscussError::ConfigError {
        message: format!(
            "{}\nA review session would fail to start. Fix the setting, or remove it with `discuss config unset [--project] <field>`.",
            problems.join("\n")
        ),
    }
}

fn render_report(report: &ConfigReport) -> String {
    let mut out = String::from(
        "Settings, lowest precedence first: default, user config, project config, environment.\n\
         Command-line flags such as --share, --no-share and --port override them for one run.\n\n",
    );

    let rows: Vec<[String; 3]> = report
        .entries
        .iter()
        .map(|entry| {
            let mut source = entry.source.label();
            if !entry.overridden.is_empty() {
                let overridden: Vec<String> =
                    entry.overridden.iter().map(|layer| layer.label()).collect();
                let _ = write!(source, ", overrides {}", overridden.join(" and "));
            }
            [entry.key.name().to_string(), entry.value.clone(), source]
        })
        .collect();
    let headers = ["FIELD", "VALUE", "SOURCE"];
    let widths: Vec<usize> = (0..2)
        .map(|column| {
            rows.iter()
                .map(|row| row[column].len())
                .chain([headers[column].len()])
                .max()
                .unwrap_or(0)
        })
        .collect();
    for row in std::iter::once(headers.map(str::to_string)).chain(rows) {
        let _ = writeln!(
            out,
            "{:<w0$}  {:<w1$}  {}",
            row[0],
            row[1],
            row[2],
            w0 = widths[0],
            w1 = widths[1]
        );
    }

    out.push_str("\nLayers:\n");
    for layer in &report.layers {
        let location = match (&layer.path, layer.source) {
            (Some(path), _) => path.display().to_string(),
            (None, ConfigSource::Env(_)) => "DISCUSS_* variables".to_string(),
            (None, _) => "(no home directory)".to_string(),
        };
        let status = match &layer.status {
            LayerStatus::NotFound => "not found",
            LayerStatus::Loaded => "loaded",
            LayerStatus::Invalid(_) => "invalid, see the error below",
        };
        let _ = writeln!(out, "  {:<15} {location} ({status})", layer.source.label());
    }

    out.push_str(
        "\nChange a setting:  discuss config set [--project] <field> <value>\n\
         Remove a setting:  discuss config unset [--project] <field>\n",
    );
    out
}

fn target_path(paths: &ConfigPaths, project: bool) -> Result<PathBuf> {
    if project {
        return Ok(paths.project.clone());
    }
    paths.user.clone().ok_or_else(|| DiscussError::ConfigError {
        message: "could not find the home directory for ~/.discuss/discuss.config.toml - \
                  use --project to write ./discuss.config.toml instead"
            .to_string(),
    })
}

fn key_for(field: &str) -> Result<ConfigKey> {
    ConfigKey::from_name(field).ok_or_else(|| {
        let names: Vec<&str> = ConfigKey::ALL.into_iter().map(ConfigKey::name).collect();
        DiscussError::ConfigError {
            message: format!(
                "unknown setting {field:?} - use one of: {}",
                names.join(", ")
            ),
        }
    })
}

fn set(paths: &ConfigPaths, project: bool, field: &str, value: &[String]) -> Result<ConfigOutput> {
    let key = key_for(field)?;
    let [raw] = value else {
        return Err(DiscussError::ConfigError {
            message: format!(
                "`discuss config set` takes one value after {} - quote a value that contains \
                 spaces, and put --project before the field",
                key.name()
            ),
        });
    };
    let new_value = parse_value(key, raw)?;
    let target = target_path(paths, project)?;
    let write_path = resolve_write_path(&target)?;
    let original = read_existing(&write_path)?.unwrap_or_default();
    let mut doc = parse_document(&original, &target)?;

    let table = doc.as_table_mut();
    match table.get_mut(key.name()) {
        Some(item) => {
            let mut new_value = new_value.clone();
            if let Some(existing) = item.as_value() {
                *new_value.decor_mut() = existing.decor().clone();
            }
            *item = Item::Value(new_value);
        }
        None => {
            table.insert(key.name(), Item::Value(new_value.clone()));
        }
    }
    let updated = doc.to_string();
    config::validate_config_file(&updated, &target)?;
    if updated != original {
        write_atomically(&write_path, &updated)?;
    }

    let shown = if key.is_sensitive() {
        REDACTED.to_string()
    } else {
        new_value.to_string().trim().to_string()
    };
    let mut output = ConfigOutput::default();
    let _ = writeln!(
        output.text,
        "Set {} = {shown} in {}",
        key.name(),
        target.display()
    );
    describe_effective(paths, key, project, &mut output);
    Ok(output)
}

fn unset(paths: &ConfigPaths, project: bool, field: &str) -> Result<ConfigOutput> {
    let key = key_for(field)?;
    let target = target_path(paths, project)?;
    let write_path = resolve_write_path(&target)?;
    let mut output = ConfigOutput::default();

    let Some(original) = read_existing(&write_path)? else {
        let _ = writeln!(
            output.text,
            "Nothing to change: {} does not exist",
            target.display()
        );
        return Ok(output);
    };
    let mut doc = parse_document(&original, &target)?;
    if !remove_key_keeping_comments(&mut doc, key.name()) {
        let _ = writeln!(
            output.text,
            "Nothing to change: {} is not set in {}",
            key.name(),
            target.display()
        );
        return Ok(output);
    }
    write_atomically(&write_path, &doc.to_string())?;

    let _ = writeln!(
        output.text,
        "Removed {} from {}",
        key.name(),
        target.display()
    );
    describe_effective(paths, key, project, &mut output);
    Ok(output)
}

/// Prints the value Discuss now uses, and notes when a higher layer wins.
fn describe_effective(paths: &ConfigPaths, key: ConfigKey, project: bool, out: &mut ConfigOutput) {
    let report = paths.report();
    let entry = report.entry(key);
    let _ = writeln!(
        out.text,
        "{} is now {} ({})",
        key.name(),
        entry.value,
        entry.source.label()
    );

    let written = if project {
        ConfigSource::ProjectConfig
    } else {
        ConfigSource::UserConfig
    };
    if rank(entry.source) > rank(written) {
        let _ = writeln!(
            out.notes,
            "note: {} takes precedence over {}, so discuss uses that value",
            describe_layer(entry.source, paths),
            written.label()
        );
    }
    if let Some(flags) = cli_flags(key) {
        let _ = writeln!(out.notes, "note: to override it for one run, use {flags}");
    }
    if project {
        let _ = writeln!(
            out.notes,
            "note: {} applies to everyone who runs discuss in this directory, and may be committed",
            paths.project.display()
        );
    }
    for problem in &report.problems {
        let _ = writeln!(out.notes, "warning: {problem}");
    }
}

fn describe_layer(source: ConfigSource, paths: &ConfigPaths) -> String {
    match source {
        ConfigSource::ProjectConfig => format!("project config ({})", paths.project.display()),
        ConfigSource::Env(name) => format!("the {name} environment variable"),
        other => other.label(),
    }
}

fn rank(source: ConfigSource) -> u8 {
    match source {
        ConfigSource::Default => 0,
        ConfigSource::UserConfig => 1,
        ConfigSource::ProjectConfig => 2,
        ConfigSource::Env(_) => 3,
    }
}

/// The CLI flags that override a setting for one run.
fn cli_flags(key: ConfigKey) -> Option<&'static str> {
    match key {
        ConfigKey::Share => Some("--share or --no-share"),
        ConfigKey::Port => Some("--port"),
        ConfigKey::AutoOpen => Some("--no-open"),
        ConfigKey::HistoryDir => Some("--history-dir"),
        ConfigKey::NoSave => Some("--no-save"),
        ConfigKey::MaxDiffBytes => Some("`discuss diff --max-diff-bytes N`"),
        _ => None,
    }
}

/// Checks a value with the rules loading uses, and converts it to TOML.
fn parse_value(key: ConfigKey, raw: &str) -> Result<Value> {
    let invalid = |expected: &str| {
        let shown = if key.is_sensitive() {
            REDACTED.to_string()
        } else {
            format!("{raw:?}")
        };
        DiscussError::ConfigError {
            message: format!(
                "invalid value {shown} for {} - expected {expected}",
                key.name()
            ),
        }
    };
    const WHOLE_NUMBER: &str = "a whole number from 0 to 9223372036854775807";

    match key {
        ConfigKey::Share | ConfigKey::AutoOpen | ConfigKey::NoSave => raw
            .parse::<bool>()
            .map(Value::from)
            .map_err(|_| invalid("true or false")),
        ConfigKey::Port => match raw.parse::<u16>() {
            Ok(port) if port > 0 => Ok(Value::from(i64::from(port))),
            _ => Err(invalid("a port from 1 to 65535")),
        },
        ConfigKey::IdleTimeoutSecs | ConfigKey::MaxDiffBytes => raw
            .parse::<u64>()
            .ok()
            .and_then(|number| usize::try_from(number).ok().map(|_| number))
            .and_then(|number| i64::try_from(number).ok())
            .map(Value::from)
            .ok_or_else(|| invalid(WHOLE_NUMBER)),
        ConfigKey::HistoryDir => {
            if raw.is_empty() || raw.starts_with('~') {
                Err(invalid(
                    "a directory path; ~ is not expanded, so use the full path",
                ))
            } else {
                Ok(Value::from(raw))
            }
        }
        ConfigKey::LogLevel => config::validate_log_filter(raw)
            .map(|()| Value::from(raw))
            .map_err(|error| invalid(&format!("a log filter such as info or debug ({error})"))),
        ConfigKey::RelayUrl => config::validate_relay_url(raw).map(|()| Value::from(raw)),
        ConfigKey::TranscriptionCommand => {
            let expected = r#"a TOML array of strings, such as '["whisper", "{filepath}"]'"#;
            match raw.parse::<Value>() {
                Ok(Value::Array(array))
                    if !array.is_empty() && array.iter().all(|item| item.is_str()) =>
                {
                    let mut value = Value::Array(array);
                    value.decor_mut().clear();
                    Ok(value)
                }
                _ => Err(invalid(expected)),
            }
        }
    }
}

/// A symlinked config file stays a symlink: Discuss writes to its target.
fn resolve_write_path(target: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            fs::canonicalize(target).map_err(|error| DiscussError::ConfigError {
                message: format!(
                    "{} is a symlink that cannot be followed ({error}) - fix or remove the link",
                    target.display()
                ),
            })
        }
        _ => Ok(target.to_path_buf()),
    }
}

fn read_existing(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(DiscussError::ConfigError {
            message: format!("could not read {}: {error}", path.display()),
        }),
    }
}

fn parse_document(source: &str, path: &Path) -> Result<DocumentMut> {
    source.parse::<DocumentMut>().map_err(|error| {
        let (line, col) = error
            .span()
            .map(|span| config::line_col_for_offset(source, span.start))
            .unwrap_or((0, 0));
        DiscussError::ConfigParseError {
            path: path.to_path_buf(),
            line,
            col,
            message: config::redact_parse_message(source, error.message()),
        }
    })
}

/// Removes a top-level key. Its comments, including comments inside an
/// array value, move to the next setting, or to the end of the file.
fn remove_key_keeping_comments(doc: &mut DocumentMut, name: &str) -> bool {
    let table = doc.as_table_mut();
    let Some(index) = table.iter().position(|(key, _)| key == name) else {
        return false;
    };
    let mut kept = String::new();
    if let Some((key, item)) = table.get_key_value(name) {
        push_comments(&mut kept, key.leaf_decor().prefix());
        if let Some(value) = item.as_value() {
            if let Value::Array(array) = value {
                for element in array.iter() {
                    push_comments(&mut kept, element.decor().prefix());
                    push_comments(&mut kept, element.decor().suffix());
                }
                push_comments(&mut kept, Some(array.trailing()));
            }
            push_comments(&mut kept, value.decor().suffix());
        }
    }
    table.remove(name);
    if kept.is_empty() {
        return true;
    }

    // Only a plain `key = value` line can take the comments in front of it.
    // A table header or a dotted key renders its decoration elsewhere.
    if let Some((mut key, Item::Value(_))) = table.iter_mut().nth(index) {
        let existing = key
            .leaf_decor()
            .prefix()
            .and_then(|raw| raw.as_str())
            .unwrap_or_default()
            .to_string();
        key.leaf_decor_mut().set_prefix(kept + &existing);
        return true;
    }
    let existing = doc.trailing().as_str().unwrap_or_default().to_string();
    let separator = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    doc.set_trailing(format!("{existing}{separator}{kept}"));
    true
}

/// Appends each comment in a piece of TOML whitespace, one per line.
fn push_comments(kept: &mut String, raw: Option<&toml_edit::RawString>) {
    let text = raw.and_then(|raw| raw.as_str()).unwrap_or_default();
    for line in text.lines() {
        if let Some(start) = line.find('#') {
            kept.push_str(line[start..].trim_end());
            kept.push('\n');
        }
    }
}

/// Writes through a temp file in the same folder, then renames it, so a
/// failed write never leaves a half-written config file.
fn write_atomically(path: &Path, contents: &str) -> Result<()> {
    let write_error = |error: &dyn std::fmt::Display| DiscussError::ConfigError {
        message: format!("could not write {}: {error}", path.display()),
    };
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|error| write_error(&error))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|error| write_error(&error))?;
    temp.write_all(contents.as_bytes())
        .map_err(|error| write_error(&error))?;
    if let Ok(metadata) = fs::metadata(path) {
        fs::set_permissions(temp.path(), metadata.permissions())
            .map_err(|error| write_error(&error))?;
    }
    temp.persist(path)
        .map_err(|error| write_error(&error.error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use tempfile::{TempDir, tempdir};

    struct Fixture {
        _dir: TempDir,
        paths: ConfigPaths,
    }

    impl Fixture {
        fn new(env: &[(&str, &str)]) -> Self {
            let dir = tempdir().expect("tempdir should be created");
            let user = dir
                .path()
                .join("home")
                .join(".discuss")
                .join(CONFIG_FILE_NAME);
            let project_dir = dir.path().join("project");
            fs::create_dir(&project_dir).expect("project dir should be created");
            let paths = ConfigPaths {
                user: Some(user),
                project: project_dir.join(CONFIG_FILE_NAME),
                env: env
                    .iter()
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect(),
            };
            Self { _dir: dir, paths }
        }

        fn user(&self) -> &Path {
            self.paths.user.as_deref().expect("user path is set")
        }

        fn write_user(&self, contents: &str) {
            fs::create_dir_all(self.user().parent().expect("user dir")).expect("mkdir");
            fs::write(self.user(), contents).expect("user config should be written");
        }

        fn read_user(&self) -> String {
            fs::read_to_string(self.user()).expect("user config should exist")
        }

        fn run(&self, action: Option<ConfigAction>) -> Result<ConfigOutput> {
            run_with(action, &self.paths).map_err(|(_, error)| error)
        }

        fn set(&self, project: bool, field: &str, value: &str) -> Result<ConfigOutput> {
            self.run(Some(ConfigAction::Set {
                project,
                field: field.to_string(),
                value: vec![value.to_string()],
            }))
        }

        fn unset(&self, project: bool, field: &str) -> Result<ConfigOutput> {
            self.run(Some(ConfigAction::Unset {
                project,
                field: field.to_string(),
            }))
        }
    }

    #[test]
    fn set_creates_the_user_config_and_reports_the_effective_value() {
        let fixture = Fixture::new(&[]);

        let output = fixture
            .set(false, "share", "true")
            .expect("set should work");

        assert_eq!(fixture.read_user(), "share = true\n");
        assert!(
            output
                .text
                .contains(&format!("Set share = true in {}", fixture.user().display()))
        );
        assert!(output.text.contains("share is now true (user config)"));
        assert!(
            output
                .notes
                .contains("to override it for one run, use --share or --no-share")
        );
        assert!(!output.notes.contains("takes precedence"));
    }

    #[test]
    fn set_changes_one_key_and_keeps_other_settings_and_comments() {
        let fixture = Fixture::new(&[]);
        let original = "# my settings\nport = 4000 # pinned\n\n# sharing\nshare = false # off for now\nno_save = true\n";
        fixture.write_user(original);

        fixture
            .set(false, "share", "true")
            .expect("set should work");

        assert_eq!(
            fixture.read_user(),
            original.replace("share = false # off", "share = true # off")
        );
    }

    #[test]
    fn set_project_writes_the_project_config_and_warns_it_may_be_committed() {
        let fixture = Fixture::new(&[]);

        let output = fixture.set(true, "port", "4000").expect("set should work");

        assert_eq!(
            fs::read_to_string(&fixture.paths.project).expect("project config should exist"),
            "port = 4000\n"
        );
        assert!(!fixture.user().exists());
        assert!(output.text.contains("port is now 4000 (project config)"));
        assert!(output.notes.contains("may be committed"));
    }

    #[test]
    fn invalid_values_are_rejected_and_leave_the_file_unchanged() {
        let fixture = Fixture::new(&[]);
        let original = "# keep me\nshare = false\n";
        fixture.write_user(original);

        for (field, value) in [
            ("share", "yes"),
            ("auto_open", "1"),
            ("port", "0"),
            ("port", "70000"),
            ("idle_timeout_secs", "-1"),
            ("max_diff_bytes", "9223372036854775808"),
            ("history_dir", "~/archives"),
            ("history_dir", ""),
            ("log_level", "a=b=c"),
            ("relay_url", "http://example.com"),
            ("relay_url", "https://dis.run/path"),
            ("transcription_command", "whisper {filepath}"),
            ("transcription_command", "[]"),
            ("transcription_command", r#"["whisper", 1]"#),
        ] {
            let error = fixture
                .set(false, field, value)
                .expect_err(&format!("{field} = {value:?} should be rejected"));
            assert!(
                matches!(error, DiscussError::ConfigError { .. }),
                "{field}: {error}"
            );
            assert_eq!(fixture.read_user(), original, "{field} = {value:?}");
        }
    }

    #[test]
    fn unknown_fields_and_extra_values_are_rejected_without_a_write() {
        let fixture = Fixture::new(&[]);

        let error = fixture
            .set(false, "colour", "red")
            .expect_err("unknown field");
        assert!(error.to_string().contains("unknown setting \"colour\""));
        assert!(error.to_string().contains("share, relay_url"));
        let error = fixture.unset(false, "colour").expect_err("unknown field");
        assert!(error.to_string().contains("unknown setting"));

        let error = fixture
            .run(Some(ConfigAction::Set {
                project: false,
                field: "port".to_string(),
                value: vec!["1".to_string(), "2".to_string()],
            }))
            .expect_err("two values");
        assert!(error.to_string().contains("takes one value"));
        assert!(!fixture.user().exists());
    }

    #[test]
    fn set_refuses_a_file_that_is_not_valid_toml() {
        let fixture = Fixture::new(&[]);
        let original = "share = = true\n";
        fixture.write_user(original);

        let error = fixture.set(false, "port", "4000").expect_err("bad TOML");

        assert!(matches!(
            error,
            DiscussError::ConfigParseError { line: 1, .. }
        ));
        assert_eq!(fixture.read_user(), original);
    }

    #[test]
    fn set_can_repair_the_setting_that_breaks_the_file() {
        let fixture = Fixture::new(&[]);
        fixture.write_user("port = 0\n");
        assert!(fixture.run(None).is_err(), "a broken file is reported");

        fixture
            .set(false, "port", "4000")
            .expect("set should repair the value");

        assert_eq!(fixture.read_user(), "port = 4000\n");
        assert!(fixture.run(None).is_ok());
    }

    #[test]
    fn set_refuses_when_another_setting_in_the_file_is_invalid() {
        let fixture = Fixture::new(&[]);
        let original = "port = 0\n";
        fixture.write_user(original);

        let error = fixture
            .set(false, "share", "true")
            .expect_err("port is invalid");

        assert!(matches!(error, DiscussError::ConfigParseError { .. }));
        assert_eq!(fixture.read_user(), original);
    }

    #[test]
    fn unset_removes_one_key_and_keeps_its_comments() {
        let fixture = Fixture::new(&[]);
        fixture.write_user("# my settings\nport = 4000 # pinned\nshare = true\n");

        let output = fixture.unset(false, "port").expect("unset should work");

        assert_eq!(
            fixture.read_user(),
            "# my settings\n# pinned\nshare = true\n"
        );
        assert!(output.text.contains("Removed port from"));
        assert!(
            output
                .text
                .contains("port is now (not set: the OS assigns one) (default)")
        );
    }

    #[test]
    fn unset_of_the_last_key_keeps_the_file_and_its_comments() {
        let fixture = Fixture::new(&[]);
        fixture.write_user("# sharing\nshare = true # on\n");

        fixture.unset(false, "share").expect("unset should work");

        assert_eq!(fixture.read_user(), "# sharing\n# on\n");
    }

    #[test]
    fn unset_keeps_comments_inside_an_array_value() {
        let fixture = Fixture::new(&[]);
        fixture.write_user(
            "transcription_command = [\n  # executable hint\n  \"whisper\",\n  \"{filepath}\", # argument hint\n]\nport = 4000\n",
        );

        fixture
            .unset(false, "transcription_command")
            .expect("unset should work");

        assert_eq!(
            fixture.read_user(),
            "# executable hint\n# argument hint\nport = 4000\n"
        );
    }

    #[test]
    fn unset_before_a_table_or_dotted_key_keeps_the_file_parseable() {
        let fixture = Fixture::new(&[]);
        for rest in ["[a]\nb = 1\n", "a.b = 1\n"] {
            fs::write(
                &fixture.paths.project,
                format!("# sharing\nshare = true # on\n{rest}"),
            )
            .expect("project config");

            fixture.unset(true, "share").expect("unset should work");

            let updated = fs::read_to_string(&fixture.paths.project).expect("project config");
            let doc: DocumentMut = updated.parse().expect("result should still parse");
            assert!(doc.get("share").is_none(), "{updated}");
            assert!(doc.get("a").is_some(), "{updated}");
            assert!(
                updated.contains("# sharing\n") && updated.contains("# on\n"),
                "{updated}"
            );
        }
    }

    #[test]
    fn set_refuses_a_file_that_would_fail_at_session_start() {
        let fixture = Fixture::new(&[]);
        for original in [
            "log_level = \"a=b=c\"\n",
            "relay_url = \"http://example.com\"\n",
        ] {
            fixture.write_user(original);

            fixture
                .set(false, "share", "true")
                .expect_err("the file has a setting that stops a session");

            assert_eq!(fixture.read_user(), original);
        }
    }

    #[test]
    fn unset_without_the_key_or_the_file_changes_nothing() {
        let fixture = Fixture::new(&[]);

        let output = fixture.unset(false, "share").expect("missing file is fine");
        assert!(output.text.contains("Nothing to change"));
        assert!(output.text.contains("does not exist"));
        assert!(!fixture.user().exists());

        let original = "port = 4000 # keep\n";
        fixture.write_user(original);
        let output = fixture.unset(false, "share").expect("missing key is fine");
        assert!(output.text.contains("Nothing to change: share is not set"));
        assert_eq!(fixture.read_user(), original);
    }

    #[test]
    fn unset_project_reports_the_value_from_the_next_layer() {
        let fixture = Fixture::new(&[]);
        fixture.write_user("share = true\n");
        fs::write(&fixture.paths.project, "share = false\n").expect("project config");

        let output = fixture.unset(true, "share").expect("unset should work");

        assert_eq!(
            fs::read_to_string(&fixture.paths.project).expect("project config stays"),
            ""
        );
        assert!(output.text.contains("share is now true (user config)"));
    }

    #[test]
    fn set_notes_when_the_project_config_takes_precedence() {
        let fixture = Fixture::new(&[]);
        fs::write(&fixture.paths.project, "share = false\n").expect("project config");

        let output = fixture
            .set(false, "share", "true")
            .expect("set should work");

        assert!(output.text.contains("share is now false (project config)"));
        assert!(output.notes.contains(&format!(
            "note: project config ({}) takes precedence over user config",
            fixture.paths.project.display()
        )));
    }

    #[test]
    fn set_notes_when_an_environment_variable_takes_precedence() {
        for project in [false, true] {
            let fixture = Fixture::new(&[("DISCUSS_SHARE", "false")]);

            let output = fixture
                .set(project, "share", "true")
                .expect("set should work");

            let written = if project {
                "project config"
            } else {
                "user config"
            };
            assert!(
                output
                    .text
                    .contains("share is now false (environment (DISCUSS_SHARE))")
            );
            assert!(output.notes.contains(&format!(
                "note: the DISCUSS_SHARE environment variable takes precedence over {written}"
            )));
        }
    }

    #[test]
    fn sensitive_values_never_appear_in_any_output() {
        let secret = "sk-SECRET-123";
        let fixture = Fixture::new(&[]);
        let command = format!(r#"["whisper", "--api-key", "{secret}", "{{filepath}}"]"#);

        let output = fixture
            .set(false, "transcription_command", &command)
            .expect("set should work");
        assert!(fixture.read_user().contains(secret), "the value is saved");
        assert!(output.text.contains("transcription_command = <redacted>"));
        assert!(
            output
                .text
                .contains("transcription_command is now <redacted>")
        );

        let report = fixture.run(None).expect("report should work");
        assert!(report.text.contains("<redacted>"));

        let error = fixture
            .set(false, "transcription_command", &format!("whisper {secret}"))
            .expect_err("not an array");
        let unset = fixture
            .unset(false, "transcription_command")
            .expect("unset");

        // A file whose value has the wrong type must not echo it either.
        fixture.write_user(&format!("transcription_command = \"whisper {secret}\"\n"));
        let (broken, load_error) = run_with(None, &fixture.paths).expect_err("the file is invalid");
        let set_error = fixture
            .set(false, "share", "true")
            .expect_err("invalid file");

        for text in [
            output.text,
            output.notes,
            report.text,
            report.notes,
            error.to_string(),
            unset.text,
            unset.notes,
            broken.text,
            load_error.to_string(),
            set_error.to_string(),
        ] {
            assert!(!text.contains(secret), "secret leaked in {text:?}");
        }
    }

    #[test]
    fn report_lists_every_setting_and_still_renders_when_a_layer_is_broken() {
        let fixture = Fixture::new(&[("DISCUSS_PORT", "not-a-port")]);
        fixture.write_user("share = true\n");

        let (output, error) = run_with(None, &fixture.paths).expect_err("env is invalid");

        for key in ConfigKey::ALL {
            assert!(output.text.contains(key.name()), "{}", key.name());
        }
        assert!(output.text.contains("user config"));
        assert!(output.text.contains("(invalid, see the error below)"));
        assert!(error.to_string().contains("DISCUSS_PORT"));
        assert!(error.to_string().contains("discuss config unset"));
    }

    #[test]
    fn report_marks_the_layers_a_setting_overrides() {
        let fixture = Fixture::new(&[("DISCUSS_SHARE", "true")]);
        fixture.write_user("share = false\nport = 4000\n");
        fs::write(&fixture.paths.project, "share = false\n").expect("project config");

        let output = fixture.run(None).expect("report should work");

        let share = output
            .text
            .lines()
            .find(|line| line.starts_with("share "))
            .expect("share row");
        assert!(
            share.contains("environment (DISCUSS_SHARE), overrides user config and project config")
        );
        let port = output
            .text
            .lines()
            .find(|line| line.starts_with("port "))
            .expect("port row");
        assert!(port.contains("4000") && port.ends_with("user config"));
    }

    #[cfg(unix)]
    #[test]
    fn set_writes_through_a_symlinked_config_file() {
        let fixture = Fixture::new(&[]);
        let real = fixture.paths.project.with_file_name("dotfiles.toml");
        fs::write(&real, "share = false\n").expect("real config");
        fs::create_dir_all(fixture.user().parent().expect("user dir")).expect("mkdir");
        std::os::unix::fs::symlink(&real, fixture.user()).expect("symlink");

        fixture
            .set(false, "share", "true")
            .expect("set should work");

        assert!(
            fs::symlink_metadata(fixture.user())
                .expect("link")
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&real).expect("real"), "share = true\n");
    }

    #[cfg(unix)]
    #[test]
    fn set_refuses_a_dangling_symlink() {
        let fixture = Fixture::new(&[]);
        fs::create_dir_all(fixture.user().parent().expect("user dir")).expect("mkdir");
        std::os::unix::fs::symlink(
            fixture.paths.project.with_file_name("gone.toml"),
            fixture.user(),
        )
        .expect("symlink");

        let error = fixture
            .set(false, "share", "true")
            .expect_err("dangling link");

        assert!(error.to_string().contains("symlink"));
    }
}
