use std::fmt::Display;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::{env, str::FromStr};

use directories::BaseDirs;
use serde::{Deserialize, Deserializer, Serialize, de};

use crate::{DiscussError, Result};

const DEFAULT_AUTO_OPEN: bool = true;
const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 600;
pub const DEFAULT_RELAY_URL: &str = "https://dis.run";

/// The config layer that turned sharing on. It decides how strictly an
/// unshareable session is treated, and it is named in the notice a shared
/// session prints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShareSource {
    UserConfig,
    ProjectConfig,
    Env,
    Cli,
}

impl ShareSource {
    pub fn describe(self) -> &'static str {
        match self {
            Self::UserConfig => "share = true in ~/.discuss/discuss.config.toml",
            Self::ProjectConfig => "share = true in ./discuss.config.toml",
            Self::Env => "DISCUSS_SHARE",
            Self::Cli => "--share",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    #[serde(default, deserialize_with = "deserialize_nonzero_port")]
    pub port: Option<u16>,
    pub auto_open: bool,
    pub idle_timeout_secs: u64,
    pub history_dir: Option<PathBuf>,
    pub no_save: bool,
    pub log_level: Option<String>,
    pub max_diff_bytes: Option<usize>,
    /// Executable and arguments; `{filepath}` is substituted without a shell.
    pub transcription_command: Option<Vec<String>>,
    /// Publish the session through the relay so another device can open it.
    pub share: bool,
    /// Base URL of the relay that shared sessions go through.
    pub relay_url: String,
    /// Which layer set `share`. `None` while it still has its default.
    #[serde(skip)]
    pub share_source: Option<ShareSource>,
}

impl Config {
    pub fn from_toml_str(source: &str, path: impl AsRef<Path>) -> Result<Self> {
        toml::from_str(source).map_err(|error| config_parse_error(path.as_ref(), source, error))
    }

    pub fn resolve(cli_overrides: ConfigOverrides) -> Result<Self> {
        let user_config_path = BaseDirs::new().map(|base_dirs| {
            base_dirs
                .home_dir()
                .join(".discuss")
                .join("discuss.config.toml")
        });
        let project_config_path = PathBuf::from("discuss.config.toml");

        Self::resolve_with_sources(
            cli_overrides,
            user_config_path.as_deref(),
            Some(project_config_path.as_path()),
            env::vars(),
        )
    }

    fn resolve_with_sources<I>(
        cli_overrides: ConfigOverrides,
        user_config_path: Option<&Path>,
        project_config_path: Option<&Path>,
        env_vars: I,
    ) -> Result<Self>
    where
        I: IntoIterator<Item = (String, String)>,
    {
        let mut config = Config::default();

        for (path, source) in [
            (user_config_path, ShareSource::UserConfig),
            (project_config_path, ShareSource::ProjectConfig),
        ] {
            let Some(path) = path else { continue };
            if let Some(layer) = read_config_layer(path)? {
                layer.apply_to(&mut config, source);
            }
        }

        ConfigLayer::from_env(env_vars)?.apply_to(&mut config, ShareSource::Env);
        cli_overrides.apply_to(&mut config);
        validate_relay_url(&config.relay_url)?;

        Ok(config)
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: None,
            auto_open: DEFAULT_AUTO_OPEN,
            idle_timeout_secs: DEFAULT_IDLE_TIMEOUT_SECS,
            history_dir: None,
            no_save: false,
            log_level: None,
            max_diff_bytes: None,
            transcription_command: None,
            share: false,
            relay_url: DEFAULT_RELAY_URL.to_string(),
            share_source: None,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ConfigOverrides {
    pub port: Option<u16>,
    pub auto_open: Option<bool>,
    pub idle_timeout_secs: Option<u64>,
    pub history_dir: Option<PathBuf>,
    pub no_save: Option<bool>,
    pub log_level: Option<String>,
    pub max_diff_bytes: Option<usize>,
    pub share: Option<bool>,
}

impl ConfigOverrides {
    fn apply_to(self, config: &mut Config) {
        if let Some(share) = self.share {
            config.share = share;
            config.share_source = Some(ShareSource::Cli);
        }

        if let Some(port) = self.port {
            config.port = Some(port);
        }

        if let Some(auto_open) = self.auto_open {
            config.auto_open = auto_open;
        }

        if let Some(idle_timeout_secs) = self.idle_timeout_secs {
            config.idle_timeout_secs = idle_timeout_secs;
        }

        if let Some(history_dir) = self.history_dir {
            config.history_dir = Some(history_dir);
        }

        if let Some(no_save) = self.no_save {
            config.no_save = no_save;
        }

        if let Some(log_level) = self.log_level {
            config.log_level = Some(log_level);
        }

        if let Some(max_diff_bytes) = self.max_diff_bytes {
            config.max_diff_bytes = Some(max_diff_bytes);
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct ConfigLayer {
    #[serde(default, deserialize_with = "deserialize_nonzero_port")]
    port: Option<u16>,
    auto_open: Option<bool>,
    idle_timeout_secs: Option<u64>,
    history_dir: Option<PathBuf>,
    no_save: Option<bool>,
    log_level: Option<String>,
    max_diff_bytes: Option<usize>,
    transcription_command: Option<Vec<String>>,
    share: Option<bool>,
    relay_url: Option<String>,
}

impl ConfigLayer {
    fn from_toml_str(source: &str, path: &Path) -> Result<Self> {
        toml::from_str(source).map_err(|error| config_parse_error(path, source, error))
    }

    fn from_env<I>(env_vars: I) -> Result<Self>
    where
        I: IntoIterator<Item = (String, String)>,
    {
        let mut layer = Self::default();

        for (name, value) in env_vars {
            match name.as_str() {
                "DISCUSS_PORT" => layer.port = Some(parse_env_port(&name, &value)?),
                "DISCUSS_AUTO_OPEN" => layer.auto_open = Some(parse_env_var(&name, &value)?),
                "DISCUSS_IDLE_TIMEOUT_SECS" => {
                    layer.idle_timeout_secs = Some(parse_env_var(&name, &value)?);
                }
                "DISCUSS_HISTORY_DIR" => layer.history_dir = Some(PathBuf::from(value)),
                "DISCUSS_NO_SAVE" => layer.no_save = Some(parse_env_var(&name, &value)?),
                "DISCUSS_LOG" => layer.log_level = Some(value),
                "DISCUSS_MAX_DIFF_BYTES" => {
                    layer.max_diff_bytes = Some(parse_env_var(&name, &value)?);
                }
                "DISCUSS_SHARE" => layer.share = Some(parse_env_var(&name, &value)?),
                "DISCUSS_RELAY_URL" => layer.relay_url = Some(value),
                _ => {}
            }
        }

        Ok(layer)
    }

    fn apply_to(self, config: &mut Config, source: ShareSource) {
        if let Some(share) = self.share {
            config.share = share;
            config.share_source = Some(source);
        }
        if let Some(relay_url) = self.relay_url {
            config.relay_url = relay_url;
        }
        if let Some(command) = self.transcription_command {
            config.transcription_command = Some(command);
        }
        if let Some(port) = self.port {
            config.port = Some(port);
        }

        if let Some(auto_open) = self.auto_open {
            config.auto_open = auto_open;
        }

        if let Some(idle_timeout_secs) = self.idle_timeout_secs {
            config.idle_timeout_secs = idle_timeout_secs;
        }

        if let Some(history_dir) = self.history_dir {
            config.history_dir = Some(history_dir);
        }

        if let Some(no_save) = self.no_save {
            config.no_save = no_save;
        }

        if let Some(log_level) = self.log_level {
            config.log_level = Some(log_level);
        }

        if let Some(max_diff_bytes) = self.max_diff_bytes {
            config.max_diff_bytes = Some(max_diff_bytes);
        }
    }
}

fn read_config_layer(path: &Path) -> Result<Option<ConfigLayer>> {
    match fs::read_to_string(path) {
        Ok(source) => ConfigLayer::from_toml_str(&source, path).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(DiscussError::ConfigParseError {
            path: path.to_path_buf(),
            line: 0,
            col: 0,
            message: format!("could not read config file: {error}"),
        }),
    }
}

/// The relay URL is a bare origin. Plain HTTP is accepted only for a relay on
/// this machine, so a shared session never crosses a network unencrypted.
fn validate_relay_url(relay_url: &str) -> Result<()> {
    let invalid = |reason: &str| DiscussError::ConfigError {
        message: format!(
            "invalid relay_url {relay_url:?}: {reason} - use a base URL such as {DEFAULT_RELAY_URL}"
        ),
    };
    let url = url::Url::parse(relay_url).map_err(|error| invalid(&error.to_string()))?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    match url.scheme() {
        "https" => {}
        "http" if local => {}
        "http" => {
            return Err(invalid(
                "plain http is only allowed for a relay on this machine",
            ));
        }
        _ => return Err(invalid("the scheme must be https")),
    }
    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid("it must not have a path, query or credentials"));
    }
    Ok(())
}

fn deserialize_nonzero_port<'de, D>(deserializer: D) -> std::result::Result<Option<u16>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<u16>::deserialize(deserializer)?
        .map(validate_nonzero_port)
        .transpose()
        .map_err(de::Error::custom)
}

fn validate_nonzero_port(port: u16) -> std::result::Result<u16, &'static str> {
    if port == 0 {
        Err("port must be between 1 and 65535")
    } else {
        Ok(port)
    }
}

fn parse_env_port(name: &str, value: &str) -> Result<u16> {
    let port = parse_env_var(name, value)?;
    validate_nonzero_port(port).map_err(|message| DiscussError::ConfigParseError {
        path: PathBuf::from(name),
        line: 0,
        col: 0,
        message: format!("invalid value {value:?}: {message}"),
    })
}

fn parse_env_var<T>(name: &str, value: &str) -> Result<T>
where
    T: FromStr,
    T::Err: Display,
{
    value
        .parse()
        .map_err(|error| DiscussError::ConfigParseError {
            path: PathBuf::from(name),
            line: 0,
            col: 0,
            message: format!("invalid value {value:?}: {error}"),
        })
}

fn config_parse_error(path: &Path, source: &str, error: toml::de::Error) -> DiscussError {
    let (line, col) = error
        .span()
        .map(|span| line_col_for_offset(source, span.start))
        .unwrap_or((0, 0));

    DiscussError::ConfigParseError {
        path: path.to_path_buf(),
        line,
        col,
        message: error.message().to_string(),
    }
}

fn line_col_for_offset(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;

    for (index, character) in source.char_indices() {
        if index >= offset {
            break;
        }

        if character == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }

    (line, col)
}

#[cfg(test)]
mod tests {
    use super::*;

    use tempfile::tempdir;

    #[test]
    fn default_config_uses_documented_values() {
        assert_eq!(
            Config::default(),
            Config {
                port: None,
                auto_open: true,
                idle_timeout_secs: 600,
                history_dir: None,
                no_save: false,
                log_level: None,
                max_diff_bytes: None,
                transcription_command: None,
                share: false,
                relay_url: "https://dis.run".to_string(),
                share_source: None,
            }
        );
    }

    #[test]
    fn deserializes_valid_toml_with_defaults_for_omitted_fields() {
        let config = Config::from_toml_str(
            r#"
port = 8888
auto_open = false
idle_timeout_secs = 30
history_dir = "/tmp/discuss-history"
no_save = true
log_level = "debug"
"#,
            "discuss.config.toml",
        )
        .expect("valid config should parse");

        assert_eq!(config.port, Some(8888));
        assert!(!config.auto_open);
        assert_eq!(config.idle_timeout_secs, 30);
        assert_eq!(
            config.history_dir,
            Some(PathBuf::from("/tmp/discuss-history"))
        );
        assert!(config.no_save);
        assert_eq!(config.log_level.as_deref(), Some("debug"));
    }

    #[test]
    fn deserializes_partial_toml_using_config_defaults() {
        let config = Config::from_toml_str(
            r#"
port = 9999
"#,
            "discuss.config.toml",
        )
        .expect("partial config should parse");

        assert_eq!(
            config,
            Config {
                port: Some(9999),
                ..Config::default()
            }
        );
    }

    #[test]
    fn rejects_zero_port_in_full_toml_with_location() {
        let error = Config::from_toml_str("port = 0\n", "/tmp/discuss.config.toml")
            .expect_err("zero TOML port should fail");

        match error {
            DiscussError::ConfigParseError {
                path,
                line,
                col,
                message,
            } => {
                assert_eq!(path, PathBuf::from("/tmp/discuss.config.toml"));
                assert_eq!(line, 1);
                assert!(col > 0);
                assert!(message.contains("port must be between 1 and 65535"));
            }
            other => panic!("expected config parse error, got {other:?}"),
        }
    }

    #[test]
    fn rejects_unknown_fields_as_config_parse_errors() {
        let error = Config::from_toml_str(
            r#"
port = 7777
porrt = 8888
"#,
            "/tmp/discuss.config.toml",
        )
        .expect_err("unknown fields should be rejected");

        match error {
            DiscussError::ConfigParseError {
                path,
                line,
                col,
                message,
            } => {
                assert_eq!(path, PathBuf::from("/tmp/discuss.config.toml"));
                assert_eq!(line, 3);
                assert!(col > 0);
                assert!(message.contains("unknown field"));
                assert!(message.contains("porrt"));
            }
            other => panic!("expected config parse error, got {other:?}"),
        }
    }

    #[test]
    fn resolve_ignores_missing_config_files() {
        let temp_dir = tempdir().expect("tempdir should be created");
        let user_path = temp_dir.path().join("missing-user.toml");
        let project_path = temp_dir.path().join("missing-project.toml");

        let config = Config::resolve_with_sources(
            ConfigOverrides::default(),
            Some(&user_path),
            Some(&project_path),
            std::iter::empty::<(String, String)>(),
        )
        .expect("missing config files should be ignored");

        assert_eq!(config, Config::default());
    }

    #[test]
    fn project_toml_overrides_user_toml_without_resetting_omitted_fields() {
        let temp_dir = tempdir().expect("tempdir should be created");
        let user_path = temp_dir.path().join("user.toml");
        let project_path = temp_dir.path().join("project.toml");

        fs::write(
            &user_path,
            r#"
port = 1111
auto_open = false
idle_timeout_secs = 20
"#,
        )
        .expect("user config should be written");
        fs::write(
            &project_path,
            r#"
port = 2222
no_save = true
"#,
        )
        .expect("project config should be written");

        let config = Config::resolve_with_sources(
            ConfigOverrides::default(),
            Some(&user_path),
            Some(&project_path),
            std::iter::empty::<(String, String)>(),
        )
        .expect("layered config should resolve");

        assert_eq!(config.port, Some(2222));
        assert!(!config.auto_open);
        assert_eq!(config.idle_timeout_secs, 20);
        assert!(config.no_save);
    }

    #[test]
    fn env_vars_override_toml_layers() {
        let temp_dir = tempdir().expect("tempdir should be created");
        let project_path = temp_dir.path().join("project.toml");

        fs::write(
            &project_path,
            r#"
port = 2222
auto_open = false
idle_timeout_secs = 20
history_dir = "/project/history"
no_save = false
log_level = "warn"
"#,
        )
        .expect("project config should be written");

        let config = Config::resolve_with_sources(
            ConfigOverrides::default(),
            None,
            Some(&project_path),
            [
                ("DISCUSS_PORT".to_string(), "3333".to_string()),
                ("DISCUSS_AUTO_OPEN".to_string(), "true".to_string()),
                ("DISCUSS_IDLE_TIMEOUT_SECS".to_string(), "40".to_string()),
                (
                    "DISCUSS_HISTORY_DIR".to_string(),
                    "/env/history".to_string(),
                ),
                ("DISCUSS_NO_SAVE".to_string(), "true".to_string()),
                ("DISCUSS_LOG".to_string(), "debug".to_string()),
            ],
        )
        .expect("env config should resolve");

        assert_eq!(config.port, Some(3333));
        assert!(config.auto_open);
        assert_eq!(config.idle_timeout_secs, 40);
        assert_eq!(config.history_dir, Some(PathBuf::from("/env/history")));
        assert!(config.no_save);
        assert_eq!(config.log_level.as_deref(), Some("debug"));
    }

    #[test]
    fn cli_overrides_win_over_env_vars() {
        let config = Config::resolve_with_sources(
            ConfigOverrides {
                port: Some(4444),
                auto_open: Some(false),
                idle_timeout_secs: Some(55),
                history_dir: Some(PathBuf::from("/cli/history")),
                no_save: Some(false),
                log_level: Some("trace".to_string()),
                max_diff_bytes: None,
                share: None,
            },
            None,
            None,
            [
                ("DISCUSS_PORT".to_string(), "3333".to_string()),
                ("DISCUSS_AUTO_OPEN".to_string(), "true".to_string()),
                ("DISCUSS_IDLE_TIMEOUT_SECS".to_string(), "40".to_string()),
                (
                    "DISCUSS_HISTORY_DIR".to_string(),
                    "/env/history".to_string(),
                ),
                ("DISCUSS_NO_SAVE".to_string(), "true".to_string()),
                ("DISCUSS_LOG".to_string(), "debug".to_string()),
            ],
        )
        .expect("cli overrides should resolve");

        assert_eq!(config.port, Some(4444));
        assert!(!config.auto_open);
        assert_eq!(config.idle_timeout_secs, 55);
        assert_eq!(config.history_dir, Some(PathBuf::from("/cli/history")));
        assert!(!config.no_save);
        assert_eq!(config.log_level.as_deref(), Some("trace"));
    }

    #[test]
    fn layered_toml_rejects_zero_port() {
        let temp_dir = tempdir().expect("tempdir should be created");
        let project_path = temp_dir.path().join("project.toml");
        fs::write(&project_path, "port = 0\n").expect("project config should be written");

        let error = Config::resolve_with_sources(
            ConfigOverrides::default(),
            None,
            Some(&project_path),
            std::iter::empty::<(String, String)>(),
        )
        .expect_err("zero port in a config layer should fail");

        assert!(matches!(
            error,
            DiscussError::ConfigParseError { path, line: 1, .. } if path == project_path
        ));
    }

    #[test]
    fn malformed_config_file_returns_path_aware_parse_error() {
        let temp_dir = tempdir().expect("tempdir should be created");
        let project_path = temp_dir.path().join("project.toml");

        fs::write(&project_path, "port = 'not a number'\n")
            .expect("project config should be written");

        let error = Config::resolve_with_sources(
            ConfigOverrides::default(),
            None,
            Some(&project_path),
            std::iter::empty::<(String, String)>(),
        )
        .expect_err("malformed config should fail");

        match error {
            DiscussError::ConfigParseError {
                path,
                line,
                col,
                message,
            } => {
                assert_eq!(path, project_path);
                assert_eq!(line, 1);
                assert!(col > 0);
                assert!(
                    message.contains("invalid type") || message.contains("expected"),
                    "unexpected parse message: {message}"
                );
            }
            other => panic!("expected config parse error, got {other:?}"),
        }
    }

    #[test]
    fn zero_env_port_returns_config_parse_error() {
        let error = Config::resolve_with_sources(
            ConfigOverrides::default(),
            None,
            None,
            [("DISCUSS_PORT".to_string(), "0".to_string())],
        )
        .expect_err("zero env port should fail");

        match error {
            DiscussError::ConfigParseError { path, message, .. } => {
                assert_eq!(path, PathBuf::from("DISCUSS_PORT"));
                assert!(message.contains("invalid value \"0\""));
                assert!(message.contains("port must be between 1 and 65535"));
            }
            other => panic!("expected config parse error, got {other:?}"),
        }
    }

    #[test]
    fn invalid_env_var_returns_config_parse_error() {
        let error = Config::resolve_with_sources(
            ConfigOverrides::default(),
            None,
            None,
            [("DISCUSS_PORT".to_string(), "not-a-port".to_string())],
        )
        .expect_err("invalid env value should fail");

        match error {
            DiscussError::ConfigParseError { path, message, .. } => {
                assert_eq!(path, PathBuf::from("DISCUSS_PORT"));
                assert!(message.contains("invalid value"));
                assert!(message.contains("not-a-port"));
            }
            other => panic!("expected config parse error, got {other:?}"),
        }
    }

    fn resolve_share(
        user: Option<&str>,
        project: Option<&str>,
        env: &[(&str, &str)],
        cli: Option<bool>,
    ) -> Result<Config> {
        let temp_dir = tempdir().expect("tempdir should be created");
        let write = |name: &str, contents: Option<&str>| {
            let path = temp_dir.path().join(name);
            if let Some(contents) = contents {
                fs::write(&path, contents).expect("config should be written");
            }
            path
        };
        let user_path = write("user.toml", user);
        let project_path = write("project.toml", project);
        Config::resolve_with_sources(
            ConfigOverrides {
                share: cli,
                ..ConfigOverrides::default()
            },
            Some(&user_path),
            Some(&project_path),
            env.iter()
                .map(|(name, value)| (name.to_string(), value.to_string())),
        )
    }

    #[test]
    fn sharing_is_off_by_default_and_points_at_the_public_relay() {
        let config = resolve_share(None, None, &[], None).expect("defaults resolve");
        assert!(!config.share);
        assert_eq!(config.share_source, None);
        assert_eq!(config.relay_url, "https://dis.run");
    }

    #[test]
    fn share_layers_record_which_one_turned_it_on() {
        let user = resolve_share(Some("share = true\n"), None, &[], None).expect("user");
        assert!(user.share);
        assert_eq!(user.share_source, Some(ShareSource::UserConfig));

        let project = resolve_share(None, Some("share = true\n"), &[], None).expect("project");
        assert!(project.share);
        assert_eq!(project.share_source, Some(ShareSource::ProjectConfig));

        // A project can turn off what the user config turned on.
        let off = resolve_share(Some("share = true\n"), Some("share = false\n"), &[], None)
            .expect("project overrides user");
        assert!(!off.share);

        let env = resolve_share(
            Some("share = false\n"),
            None,
            &[("DISCUSS_SHARE", "true")],
            None,
        )
        .expect("env");
        assert!(env.share);
        assert_eq!(env.share_source, Some(ShareSource::Env));

        let cli =
            resolve_share(None, None, &[("DISCUSS_SHARE", "false")], Some(true)).expect("cli");
        assert!(cli.share);
        assert_eq!(cli.share_source, Some(ShareSource::Cli));

        let no_share = resolve_share(
            Some("share = true\n"),
            Some("share = true\n"),
            &[("DISCUSS_SHARE", "true")],
            Some(false),
        )
        .expect("--no-share");
        assert!(!no_share.share);
    }

    #[test]
    fn relay_url_layers_and_is_validated() {
        let config = resolve_share(
            Some("relay_url = \"https://relay.example\"\n"),
            None,
            &[],
            None,
        )
        .expect("user relay_url");
        assert_eq!(config.relay_url, "https://relay.example");

        let config = resolve_share(
            Some("relay_url = \"https://relay.example\"\n"),
            None,
            &[("DISCUSS_RELAY_URL", "http://localhost:8787")],
            None,
        )
        .expect("env relay_url");
        assert_eq!(config.relay_url, "http://localhost:8787");

        for bad in [
            "http://relay.example",
            "ws://dis.run",
            "https://dis.run/v1",
            "https://dis.run?x=1",
            "https://user@dis.run",
            "not a url",
        ] {
            let error = resolve_share(None, None, &[("DISCUSS_RELAY_URL", bad)], None)
                .expect_err("invalid relay_url should fail");
            assert!(
                matches!(&error, DiscussError::ConfigError { message } if message.contains("invalid relay_url")),
                "{bad}: {error:?}"
            );
        }
    }

    #[test]
    fn invalid_share_value_returns_config_parse_error() {
        let error = resolve_share(None, None, &[("DISCUSS_SHARE", "yes")], None)
            .expect_err("invalid share value should fail");
        assert!(
            matches!(error, DiscussError::ConfigParseError { .. }),
            "{error:?}"
        );
    }
}
