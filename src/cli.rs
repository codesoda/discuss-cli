use std::path::PathBuf;

use clap::{Parser, Subcommand};

macro_rules! help_footer {
    () => {
        "\
Exit codes:
  0  Clean exit (Done, or update completed)
  1  Generic failure (file not found, render error, etc.)
  2  Configuration / parse error
  3  Port already in use (or other server bind failure)
  5  Interrupted (Ctrl+C)

Docs: https://github.com/codesoda/discuss-cli
LLM ref: https://github.com/codesoda/discuss-cli/blob/main/llms.txt"
    };
}

/// Shown by `discuss -h`.
const HELP_FOOTER: &str = concat!(
    "Run `discuss help` for common tasks with examples.\n\n",
    help_footer!()
);

/// Shown by `discuss help`, `discuss --help` and bare `discuss`. It is grouped
/// by what the user wants to do, so an agent can start here without knowing
/// the command names.
const LONG_HELP_FOOTER: &str = concat!(
    "\
Common tasks:
  Review files with your agent
    discuss plan.md                         one markdown file
    discuss plan.md notes.md mock.png       several files in one session
    cat notes.md | discuss -                markdown from stdin
  Review a git diff (see `discuss help diff`)
    discuss diff                            staged changes
    discuss diff --unstaged                 working tree changes
    discuss diff main...feature             a commit range
  Discuss a GitHub pull request without changing GitHub (see `discuss help pr`)
    discuss pr https://github.com/OWNER/REPO/pull/123
  Review an HTML prototype or a running website
    discuss mock.html
    discuss http://localhost:3000
  Share a review so another device can open it
    discuss --share plan.md                 share this review
    discuss config set share true           share every review by default
    discuss config                          check which setting discuss uses
    discuss --no-share plan.md              keep this review on this machine
  See and change settings (see `discuss help config` for every setting)
    discuss config                          show each setting, its value and its source
    discuss config set share true           save it in ~/.discuss/discuss.config.toml
    discuss config set --project port 4000  save it in ./discuss.config.toml for this directory
    discuss config unset share              remove a saved setting
  Try discuss without an agent
    discuss demo
  Update discuss
    discuss update --check                  check for a newer release
    discuss update                          install it

",
    help_footer!()
);

#[derive(Debug, Parser)]
#[command(
    name = "discuss",
    version,
    about = "Launch a live bidirectional document or website review session.",
    subcommand_precedence_over_arg = true,
    after_help = HELP_FOOTER,
    after_long_help = LONG_HELP_FOOTER
)]
pub struct Args {
    #[arg(
        long,
        value_name = "N",
        value_parser = clap::value_parser!(u16).range(1..),
        help = "Bind the local review server to this exact port; when omitted, the OS assigns a port"
    )]
    pub port: Option<u16>,

    #[arg(long, help = "Do not open the browser after the server starts")]
    pub no_open: bool,

    #[arg(long, help = "Do not write a history archive when the review is done")]
    pub no_save: bool,

    #[arg(
        long,
        value_name = "PATH",
        help = "Write history archives under this directory for this invocation"
    )]
    pub history_dir: Option<PathBuf>,

    #[arg(
        long,
        overrides_with = "no_share",
        help = "Share this session through the relay so another device can open it"
    )]
    pub share: bool,

    #[arg(
        long,
        overrides_with = "share",
        help = "Keep this session on this machine, even when the config turns sharing on"
    )]
    pub no_share: bool,

    #[arg(
        long,
        value_name = "SPEC",
        help = "Configure review-finish verdict options. Must appear before the diff subcommand; quote '|' in shells."
    )]
    pub verdict_options: Option<String>,

    #[arg(
        long,
        value_name = "TEXT",
        help = "Prompt shown above verdict options. Ignored unless --verdict-options is also set."
    )]
    pub verdict_prompt: Option<String>,

    #[arg(
        value_name = "FILE_OR_URL",
        help = "One or more files to review together, or one HTTP/S URL for live website review. Use `-` to read from stdin; bare `discuss` with piped stdin also reads from stdin."
    )]
    pub files: Vec<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    #[command(
        about = "Explicitly check for and install discuss updates.",
        long_about = "Explicitly check for and install discuss updates.\n\n\
Updates are explicit-only: discuss never checks for updates automatically, so no env opt-out is needed."
    )]
    Update(UpdateArgs),

    #[command(
        about = "Review a git diff in the browser.",
        long_about = "Review a git diff in the browser.\n\n\
Defaults to the staged diff (git diff --cached). Pass --unstaged for the working tree, or pass\n\
<range> arguments through to `git diff` (e.g. HEAD~3..HEAD or main...feature).\n\n\
Combines with the file list: `discuss plan.md diff HEAD~1..HEAD` reviews the markdown file and\n\
the diff together in one session."
    )]
    Diff(DiffArgs),

    #[command(
        about = "Discuss a GitHub pull request without changing GitHub.",
        long_about = "Discuss a GitHub pull request without changing GitHub.\n\n\
Accepts a full https://github.com/OWNER/REPO/pull/NUMBER URL only. discuss uses the\n\
already-authenticated gh CLI to load the PR automatically; install gh and run `gh auth login`\n\
first. Nothing is posted to GitHub. Done finishes the discussion with a transcript.\n\n\
Sharing follows your usual settings. Anyone with the link can read code and comments,\n\
download review files, participate and finish the session. The HTTPS relay is not\n\
end-to-end encrypted. Use --no-share to keep this review local.\n\n\
Example: `discuss pr https://github.com/acme/app/pull/123 --share`."
    )]
    Pr(PrArgs),

    #[command(
        about = "Open self-contained tour, example PR, and local-app review scenarios.",
        long_about = "Open three self-contained review scenarios from one command.\n\n\
Use the in-page switcher to explore the existing six-file Feature tour, a synthetic\n\
Example PR with imported discussion threads, and a bundled running\n\
Local app inspected through the production live proxy. A deterministic Demo agent replies\n\
to comments entirely in-process. No agent session, LLM, gh command, GitHub authentication,\n\
external app process, public network, or history archive is required.\n\n\
With --port N, demo reserves loopback ports N through N+4. Without it, the OS assigns all\n\
five ports. Top-level flags must come first: `discuss --port 4000 --no-open demo`."
    )]
    Demo,

    #[command(
        about = "Show discuss settings and where they come from, or change them.",
        long_about = CONFIG_LONG_ABOUT,
        after_help = CONFIG_EXAMPLES,
        after_long_help = CONFIG_EXAMPLES
    )]
    Config(ConfigArgs),
}

const CONFIG_LONG_ABOUT: &str = "\
Show discuss settings and where they come from, or change them.

Settings come from these layers, lowest precedence first: defaults, the user config
(~/.discuss/discuss.config.toml), the project config (./discuss.config.toml in the current
directory), DISCUSS_* environment variables, and then command-line flags for one run.

`discuss config` shows each setting, the value discuss uses, and where it comes from.
`discuss config set` and `discuss config unset` change the user config, or the project config
with --project. They check the value first, and keep other settings and comments. A project
config applies to everyone who runs discuss in that directory, and may be committed.

Settings:
  share                  true or false: share every review through the relay (DISCUSS_SHARE)
  relay_url              relay base URL, default https://dis.run (DISCUSS_RELAY_URL)
  port                   fixed port for the review server (DISCUSS_PORT)
  auto_open              true or false: open the browser at start (DISCUSS_AUTO_OPEN)
  idle_timeout_secs      seconds of quiet before suggesting Done, 0 turns it off
                         (DISCUSS_IDLE_TIMEOUT_SECS)
  history_dir            folder for review history archives (DISCUSS_HISTORY_DIR)
  no_save                true or false: skip history archives (DISCUSS_NO_SAVE)
  log_level              log filter such as info or debug (DISCUSS_LOG)
  max_diff_bytes         diff size cap in bytes, 0 turns it off (DISCUSS_MAX_DIFF_BYTES)
  transcription_command  voice-note command as a TOML array of strings; it may hold a
                         secret, so discuss shows it as <redacted>";

const CONFIG_EXAMPLES: &str = "\
Examples:
  discuss config                          show every setting and its source
  discuss config set share true           share every review by default
  discuss config set --project port 4000  use port 4000 in this directory only
  discuss config set transcription_command '[\"whisper\", \"{filepath}\"]'
  discuss config unset share              go back to the default
  discuss --no-share plan.md              keep one review local while share = true";

#[derive(Debug, clap::Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub action: Option<ConfigAction>,
}

#[derive(Debug, Subcommand)]
pub enum ConfigAction {
    #[command(
        about = "Save one setting in the user config, or the project config with --project.",
        after_help = CONFIG_EXAMPLES
    )]
    Set {
        #[arg(
            long,
            help = "Write ./discuss.config.toml in the current directory instead of the user config"
        )]
        project: bool,

        #[arg(value_name = "FIELD", help = "Setting name, such as share or port")]
        field: String,

        #[arg(
            value_name = "VALUE",
            required = true,
            num_args = 1..,
            trailing_var_arg = true,
            allow_hyphen_values = true,
            help = "New value; quote a value that contains spaces"
        )]
        value: Vec<String>,
    },

    #[command(
        about = "Remove one setting from the user config, or the project config with --project.",
        after_help = CONFIG_EXAMPLES
    )]
    Unset {
        #[arg(
            long,
            help = "Edit ./discuss.config.toml in the current directory instead of the user config"
        )]
        project: bool,

        #[arg(value_name = "FIELD", help = "Setting name, such as share or port")]
        field: String,
    },
}

#[derive(Debug, clap::Args)]
pub struct PrArgs {
    #[arg(
        value_name = "FULL_GITHUB_PR_URL",
        help = "Full GitHub pull request URL: https://github.com/OWNER/REPO/pull/NUMBER"
    )]
    pub url: String,

    #[arg(
        long,
        value_name = "N",
        default_value_t = 10,
        help = "Include N unchanged context lines around each PR diff hunk"
    )]
    pub unified: u32,

    /// Share this review through the relay.
    #[arg(long, overrides_with = "no_share")]
    pub share: bool,

    /// Keep this review local even when sharing is enabled.
    #[arg(long, overrides_with = "share")]
    pub no_share: bool,
}

#[derive(Debug, clap::Args)]
pub struct DiffArgs {
    #[arg(
        long,
        conflicts_with = "args",
        help = "Show the working tree diff (git diff) instead of the staged diff (git diff --cached)."
    )]
    pub unstaged: bool,

    #[arg(
        long,
        value_name = "BYTES",
        help = "Override the diff size cap (default 5 MB). Use 0 to disable the cap."
    )]
    pub max_diff_bytes: Option<usize>,

    #[arg(
        value_name = "ARG",
        trailing_var_arg = true,
        allow_hyphen_values = true,
        help = "Additional arguments forwarded to `git diff` (e.g. HEAD~3..HEAD)."
    )]
    pub args: Vec<String>,
}

#[derive(Debug, clap::Args)]
pub struct UpdateArgs {
    #[arg(
        long,
        conflicts_with = "yes",
        help = "Check GitHub Releases for a newer version. This is explicit-only; discuss never checks automatically."
    )]
    pub check: bool,

    #[arg(
        short = 'y',
        long = "yes",
        conflicts_with = "check",
        help = "Download and install the latest release without an interactive prompt"
    )]
    pub yes: bool,
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, Parser, error::ErrorKind};

    use super::*;

    #[test]
    fn bare_command_parses_with_no_file_or_subcommand() {
        let args = Args::try_parse_from(["discuss"]).expect("bare command should parse");

        assert!(args.files.is_empty());
        assert!(args.command.is_none());
    }

    #[test]
    fn parses_stdin_dash_argument() {
        let args = Args::try_parse_from(["discuss", "-"]).expect("dash should parse as stdin");

        assert_eq!(args.files, vec![PathBuf::from("-")]);
    }

    #[test]
    fn parses_markdown_file_argument() {
        let args = Args::try_parse_from(["discuss", "plan.md"]).expect("file arg should parse");

        assert_eq!(args.port, None);
        assert!(!args.no_open);
        assert!(!args.no_save);
        assert_eq!(args.history_dir, None);
        assert_eq!(args.verdict_options, None);
        assert_eq!(args.verdict_prompt, None);
        assert_eq!(args.files, vec![PathBuf::from("plan.md")]);
        assert!(args.command.is_none());
    }

    #[test]
    fn parses_multiple_file_arguments() {
        let args = Args::try_parse_from(["discuss", "a.md", "b.md", "c.md"])
            .expect("multi file args should parse");

        assert_eq!(
            args.files,
            vec![
                PathBuf::from("a.md"),
                PathBuf::from("b.md"),
                PathBuf::from("c.md"),
            ]
        );
        assert!(args.command.is_none());
    }

    #[test]
    fn parses_mixed_stdin_and_file_arguments() {
        let args = Args::try_parse_from(["discuss", "a.md", "-", "b.md"])
            .expect("mixed stdin + files should parse");

        assert_eq!(
            args.files,
            vec![
                PathBuf::from("a.md"),
                PathBuf::from("-"),
                PathBuf::from("b.md"),
            ]
        );
    }

    #[test]
    fn parses_diff_subcommand_with_defaults() {
        let args = Args::try_parse_from(["discuss", "diff"]).expect("diff should parse");

        assert!(args.files.is_empty());
        let Some(Commands::Diff(diff_args)) = args.command else {
            panic!("expected diff subcommand");
        };
        assert!(!diff_args.unstaged);
        assert!(diff_args.args.is_empty());
        assert_eq!(diff_args.max_diff_bytes, None);
    }

    #[test]
    fn parses_diff_subcommand_with_unstaged_flag() {
        let args =
            Args::try_parse_from(["discuss", "diff", "--unstaged"]).expect("unstaged parses");

        let Some(Commands::Diff(diff_args)) = args.command else {
            panic!("expected diff subcommand");
        };
        assert!(diff_args.unstaged);
        assert!(diff_args.args.is_empty());
    }

    #[test]
    fn parses_diff_subcommand_with_range_args() {
        let args = Args::try_parse_from(["discuss", "diff", "HEAD~3..HEAD"]).expect("range parses");

        let Some(Commands::Diff(diff_args)) = args.command else {
            panic!("expected diff subcommand");
        };
        assert!(!diff_args.unstaged);
        assert_eq!(diff_args.args, vec!["HEAD~3..HEAD".to_string()]);
    }

    #[test]
    fn parses_diff_subcommand_with_max_diff_bytes() {
        let args = Args::try_parse_from(["discuss", "diff", "--max-diff-bytes", "1048576"])
            .expect("max-diff-bytes parses");

        let Some(Commands::Diff(diff_args)) = args.command else {
            panic!("expected diff subcommand");
        };
        assert_eq!(diff_args.max_diff_bytes, Some(1_048_576));
    }

    #[test]
    fn rejects_unstaged_with_range_args() {
        let error = Args::try_parse_from(["discuss", "diff", "--unstaged", "HEAD~3..HEAD"])
            .expect_err("unstaged with range should conflict");

        assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn parses_files_combined_with_diff_subcommand() {
        let args = Args::try_parse_from(["discuss", "plan.md", "notes.md", "diff", "HEAD~1..HEAD"])
            .expect("files + diff should parse");

        assert_eq!(
            args.files,
            vec![PathBuf::from("plan.md"), PathBuf::from("notes.md")]
        );
        let Some(Commands::Diff(diff_args)) = args.command else {
            panic!("expected diff subcommand");
        };
        assert_eq!(diff_args.args, vec!["HEAD~1..HEAD".to_string()]);
    }

    #[test]
    fn parses_files_combined_with_bare_diff() {
        let args =
            Args::try_parse_from(["discuss", "plan.md", "diff"]).expect("file + diff parses");

        assert_eq!(args.files, vec![PathBuf::from("plan.md")]);
        assert!(matches!(args.command, Some(Commands::Diff(_))));
    }

    #[test]
    fn parses_port_override() {
        let args = Args::try_parse_from(["discuss", "--port", "8888", "plan.md"])
            .expect("port arg should parse");

        assert_eq!(args.port, Some(8888));
        assert!(!args.no_open);
        assert!(!args.no_save);
        assert_eq!(args.history_dir, None);
        assert_eq!(args.files, vec![PathBuf::from("plan.md")]);
    }

    #[test]
    fn parses_verdict_flags_before_file() {
        let args = Args::try_parse_from([
            "discuss",
            "--verdict-options",
            "approved:Approve:positive|declined:Decline:negative!",
            "--verdict-prompt",
            "Final verdict?",
            "plan.md",
        ])
        .expect("verdict args should parse");

        assert_eq!(
            args.verdict_options,
            Some("approved:Approve:positive|declined:Decline:negative!".to_string())
        );
        assert_eq!(args.verdict_prompt, Some("Final verdict?".to_string()));
        assert_eq!(args.files, vec![PathBuf::from("plan.md")]);
    }

    #[test]
    fn parses_verdict_flags_before_diff_subcommand() {
        let args = Args::try_parse_from([
            "discuss",
            "--verdict-options",
            "approved|declined",
            "diff",
            "HEAD~1..HEAD",
        ])
        .expect("verdict args before diff should parse");

        assert_eq!(args.verdict_options, Some("approved|declined".to_string()));
        let Some(Commands::Diff(diff_args)) = args.command else {
            panic!("expected diff subcommand");
        };
        assert_eq!(diff_args.args, vec!["HEAD~1..HEAD".to_string()]);
    }

    #[test]
    fn parses_no_open_flag() {
        let args = Args::try_parse_from(["discuss", "--no-open", "plan.md"])
            .expect("no-open arg should parse");

        assert!(args.no_open);
        assert!(!args.no_save);
        assert_eq!(args.history_dir, None);
        assert_eq!(args.files, vec![PathBuf::from("plan.md")]);
    }

    #[test]
    fn parses_history_archive_flags() {
        let args = Args::try_parse_from([
            "discuss",
            "--no-save",
            "--history-dir",
            "/tmp/discuss-history",
            "plan.md",
        ])
        .expect("history archive flags should parse");

        assert!(args.no_save);
        assert_eq!(
            args.history_dir,
            Some(PathBuf::from("/tmp/discuss-history"))
        );
        assert_eq!(args.files, vec![PathBuf::from("plan.md")]);
    }

    #[test]
    fn rejects_zero_port_override() {
        let error = Args::try_parse_from(["discuss", "--port", "0", "plan.md"])
            .expect_err("port 0 should be rejected");

        assert_eq!(error.kind(), ErrorKind::ValueValidation);
    }

    #[test]
    fn parses_pr_subcommand_with_full_url() {
        let args = Args::try_parse_from([
            "discuss",
            "pr",
            "https://github.com/codesoda/discuss-cli/pull/51",
        ])
        .expect("PR command should parse");

        let Some(Commands::Pr(pr_args)) = args.command else {
            panic!("expected pr subcommand");
        };
        assert_eq!(
            pr_args.url,
            "https://github.com/codesoda/discuss-cli/pull/51"
        );
        assert_eq!(pr_args.unified, 10);
    }

    #[test]
    fn parses_pr_subcommand_unified_context_override() {
        let args = Args::try_parse_from([
            "discuss",
            "pr",
            "https://github.com/codesoda/discuss-cli/pull/51",
            "--unified=4",
        ])
        .expect("PR unified override should parse");

        let Some(Commands::Pr(pr_args)) = args.command else {
            panic!("expected pr subcommand");
        };
        assert_eq!(pr_args.unified, 4);
    }

    #[test]
    fn pr_subcommand_requires_url() {
        let error = Args::try_parse_from(["discuss", "pr"])
            .expect_err("PR command without URL should fail");

        assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
    }

    #[test]
    fn pr_accepts_sharing_flags_after_the_url() {
        for flag in ["--share", "--no-share"] {
            let args = Args::try_parse_from([
                "discuss",
                "pr",
                "https://github.com/acme/app/pull/123",
                flag,
            ])
            .unwrap();
            let Some(Commands::Pr(pr)) = args.command else {
                panic!("expected pr subcommand")
            };
            assert_eq!(pr.share, flag == "--share");
            assert_eq!(pr.no_share, flag == "--no-share");
            assert!(Args::try_parse_from(["discuss", "demo", flag]).is_err());
        }
    }

    #[test]
    fn pr_help_documents_read_only_automatic_workflow() {
        let mut command = Args::command();
        let pr = command
            .find_subcommand_mut("pr")
            .expect("pr subcommand should exist");
        let help = pr.render_long_help().to_string();

        for expected in [
            "full https://github.com/OWNER/REPO/pull/NUMBER URL only",
            "authenticated gh CLI",
            "load the PR automatically",
            "gh auth login",
            "--unified <N>",
            "Nothing is posted to GitHub",
            "Done finishes the discussion",
            "--no-share",
        ] {
            assert!(
                help.contains(expected),
                "expected pr help to contain {expected:?}\n{help}"
            );
        }
    }

    #[test]
    fn parses_demo_subcommand() {
        let args = Args::try_parse_from(["discuss", "demo"]).expect("demo should parse");

        assert!(args.files.is_empty());
        assert!(matches!(args.command, Some(Commands::Demo)));
    }

    #[test]
    fn parses_demo_with_flags_before_subcommand() {
        let args = Args::try_parse_from(["discuss", "--port", "4000", "--no-open", "demo"])
            .expect("flags before demo should parse");

        assert_eq!(args.port, Some(4000));
        assert!(args.no_open);
        assert!(matches!(args.command, Some(Commands::Demo)));
    }

    #[test]
    fn parses_verdict_options_before_demo_subcommand() {
        let args = Args::try_parse_from(["discuss", "--verdict-options", "Ship it,Hold", "demo"])
            .expect("verdict options before demo should parse");

        assert_eq!(args.verdict_options, Some("Ship it,Hold".to_string()));
        assert!(matches!(args.command, Some(Commands::Demo)));
    }

    #[test]
    fn help_lists_demo_subcommand() {
        let help = Args::command().render_long_help().to_string();

        assert!(
            help.contains("demo")
                && help.contains("self-contained tour, example PR, and local-app review scenarios"),
            "expected help to list the demo subcommand\n{help}"
        );
    }

    #[test]
    fn demo_help_documents_flag_ordering() {
        let mut command = Args::command();
        let demo = command
            .find_subcommand_mut("demo")
            .expect("demo subcommand should exist");
        let help = demo.render_long_help().to_string();

        for expected in [
            "Open three self-contained review scenarios from one command.",
            "Feature tour",
            "Example PR",
            "production live proxy",
            "No agent session, LLM, gh command, GitHub authentication",
            "public network, or history archive is required",
            "five ports",
            "Top-level flags must come first",
            "discuss --port 4000 --no-open demo",
        ] {
            assert!(
                help.contains(expected),
                "expected demo help to contain {expected:?}\n{help}"
            );
        }
    }

    #[test]
    fn parses_update_subcommand() {
        let args = Args::try_parse_from(["discuss", "update"]).expect("update should parse");

        assert_eq!(args.port, None);
        assert!(!args.no_open);
        assert!(!args.no_save);
        assert_eq!(args.history_dir, None);
        assert!(args.files.is_empty());
        assert!(matches!(
            args.command,
            Some(Commands::Update(UpdateArgs {
                check: false,
                yes: false
            }))
        ));
    }

    #[test]
    fn parses_update_check_flag() {
        let args =
            Args::try_parse_from(["discuss", "update", "--check"]).expect("update check parses");

        assert!(matches!(
            args.command,
            Some(Commands::Update(UpdateArgs {
                check: true,
                yes: false
            }))
        ));
    }

    #[test]
    fn parses_update_yes_flag() {
        let args = Args::try_parse_from(["discuss", "update", "-y"]).expect("update yes parses");

        assert!(matches!(
            args.command,
            Some(Commands::Update(UpdateArgs {
                check: false,
                yes: true
            }))
        ));
    }

    #[test]
    fn rejects_update_check_with_yes() {
        let error = Args::try_parse_from(["discuss", "update", "--check", "--yes"])
            .expect_err("check and yes should conflict");

        assert_eq!(error.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn help_contains_exit_codes_and_references() {
        let help = Args::command().render_long_help().to_string();

        for expected in [
            "Exit codes:",
            "0  Clean exit",
            "1  Generic failure",
            "2  Configuration / parse error",
            "3  Port already in use",
            "5  Interrupted",
            "Docs:",
            "LLM ref:",
            "--no-save",
            "--history-dir",
            "--verdict-options",
            "--verdict-prompt",
        ] {
            assert!(
                help.contains(expected),
                "expected help to contain {expected:?}\n{help}"
            );
        }
    }

    #[test]
    fn version_reports_package_version() {
        let error =
            Args::try_parse_from(["discuss", "--version"]).expect_err("--version should exit");

        assert_eq!(error.kind(), ErrorKind::DisplayVersion);
        assert!(error.to_string().contains(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn update_help_mentions_explicit_only_checks() {
        let mut command = Args::command();
        let update = command
            .find_subcommand_mut("update")
            .expect("update subcommand should exist");
        let help = update.render_long_help().to_string();

        for expected in [
            "Explicitly check for and install discuss updates.",
            "Updates are explicit-only",
            "no env opt-out is needed",
            "--check",
            "--yes",
        ] {
            assert!(
                help.contains(expected),
                "expected update help to contain {expected:?}\n{help}"
            );
        }
    }

    #[test]
    fn parses_config_subcommands() {
        let args = Args::try_parse_from(["discuss", "config"]).expect("config should parse");
        assert!(matches!(
            args.command,
            Some(Commands::Config(ConfigArgs { action: None }))
        ));

        let args = Args::try_parse_from(["discuss", "config", "set", "--project", "share", "true"])
            .expect("config set should parse");
        let Some(Commands::Config(ConfigArgs {
            action:
                Some(ConfigAction::Set {
                    project,
                    field,
                    value,
                }),
        })) = args.command
        else {
            panic!("expected config set");
        };
        assert!(project);
        assert_eq!(field, "share");
        assert_eq!(value, ["true"]);

        let args = Args::try_parse_from(["discuss", "config", "unset", "--project", "port"])
            .expect("config unset should parse");
        assert!(matches!(
            args.command,
            Some(Commands::Config(ConfigArgs {
                action: Some(ConfigAction::Unset { project: true, ref field }),
            })) if field == "port"
        ));
    }

    #[test]
    fn config_set_collects_unquoted_values_instead_of_echoing_them() {
        let args = Args::try_parse_from([
            "discuss",
            "config",
            "set",
            "transcription_command",
            "whisper",
            "--api-key",
            "SECRET",
        ])
        .expect("extra words are collected, then rejected by discuss without echoing them");
        let Some(Commands::Config(ConfigArgs {
            action: Some(ConfigAction::Set { value, .. }),
        })) = args.command
        else {
            panic!("expected config set");
        };
        assert_eq!(value, ["whisper", "--api-key", "SECRET"]);
    }

    #[test]
    fn config_set_requires_a_value() {
        assert!(Args::try_parse_from(["discuss", "config", "set", "share"]).is_err());
    }

    #[test]
    fn a_file_path_named_config_is_still_reviewed() {
        let args = Args::try_parse_from(["discuss", "./config"]).expect("path should parse");
        assert!(args.command.is_none());
        assert_eq!(args.files, [PathBuf::from("./config")]);
    }

    /// The issue's acceptance check: from "share my reviews by default", an
    /// agent that starts at `discuss help` finds how to set the default, check
    /// it, and keep one review local, and finds the other common tasks.
    #[test]
    fn long_help_groups_common_tasks_with_runnable_examples() {
        let help = Args::command().render_long_help().to_string();

        for expected in [
            "Common tasks:",
            "discuss config set share true",
            "discuss config ",
            "discuss --no-share plan.md",
            "discuss config set --project",
            "discuss config unset share",
            "discuss diff",
            "discuss pr https://github.com/OWNER/REPO/pull/123",
            "discuss http://localhost:3000",
            "discuss demo",
            "discuss update",
            "discuss help config",
        ] {
            assert!(
                help.contains(expected),
                "expected long help to contain {expected:?}\n{help}"
            );
        }

        let short = Args::command().render_help().to_string();
        assert!(short.contains("Run `discuss help` for common tasks"));
    }

    #[test]
    fn config_help_lists_every_setting_and_the_precedence() {
        let mut command = Args::command();
        let config = command
            .find_subcommand_mut("config")
            .expect("config subcommand should exist");
        let help = config.render_long_help().to_string();

        for key in crate::config::ConfigKey::ALL {
            assert!(help.contains(key.name()), "missing {}\n{help}", key.name());
            if let Some(name) = key.env_var() {
                assert!(help.contains(name), "missing {name}\n{help}");
            }
        }
        for expected in [
            "~/.discuss/discuss.config.toml",
            "./discuss.config.toml",
            "lowest precedence first",
            "<redacted>",
            "--no-share",
        ] {
            assert!(help.contains(expected), "missing {expected:?}\n{help}");
        }
    }
}
