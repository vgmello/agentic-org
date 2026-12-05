//! Output-flag hoisting and explicit-mode validation for `agentic-org` passthrough and local
//! operator verbs. Leaf helper module: depends only on `crate::error`, `org_cli_shell`, and
//! `org_agent_cli` (never `crate::features` or `crate::cli`).

use org_cli_shell::context::{ExecutionContext, Modes, OutputFormat};

use crate::error::CliError;

/// Output/preview flags passed explicitly on the CLI (before or after the subcommand), kept
/// distinct from `AGENT_OS_FORMAT` / agent-harness PTY defaults so `serve`/`setup`/`recovery`
/// only refuse explicit CLI flags and explicit flags cleanly beat `AGENT_OS_FORMAT`.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ExplicitOutput {
    pub(crate) json: bool,
    pub(crate) quiet: bool,
    pub(crate) format: Option<OutputFormat>,
    /// True when a command carried `--format <...>` inside its trailing words.
    pub(crate) table_format: bool,
    /// Parsed format of `table_format` when it named a known format (`json`, `yaml`, `compact`).
    pub(crate) table_format_kind: Option<OutputFormat>,
    pub(crate) dry_run: bool,
}

impl ExplicitOutput {
    pub(crate) fn has_format_flag(self) -> bool {
        self.format.is_some() || self.table_format
    }

    pub(crate) fn has_output_override(self) -> bool {
        self.json || self.quiet || self.has_format_flag()
    }

    pub(crate) fn has_non_json_format(self) -> bool {
        self.format.is_some_and(|f| f != OutputFormat::Json)
            || (self.table_format && self.table_format_kind != Some(OutputFormat::Json))
    }
}

#[derive(Default)]
pub(crate) struct HoistedFlags {
    pub(crate) json: bool,
    pub(crate) quiet: bool,
    pub(crate) format: Option<OutputFormat>,
    pub(crate) table_format: bool,
    pub(crate) table_format_kind: Option<OutputFormat>,
    pub(crate) passthrough_meta: bool,
}

fn norm_note_verb(v: &str) -> &str {
    if v == "get" {
        "inspect"
    } else {
        v
    }
}

fn resource_and_verb(words: &[String]) -> Option<(&str, &str)> {
    match words {
        [a, b, v, ..] if a == "task" && b == "note" => Some(("note", norm_note_verb(v))),
        [a, v, ..] if a == "task-note" || a == "note" => Some(("note", norm_note_verb(v))),
        [a, ..] if a == "who" => Some(("directory", "list")),
        [r, v, ..] => Some((r.as_str(), v.as_str())),
        _ => None,
    }
}

fn command_path_words(words: &[String]) -> usize {
    match words {
        [a, ..] if a == "who" => 1,
        [a, b, ..] if a == "task" && b == "note" => 3,
        _ => 2,
    }
}

fn office_flag_takes_value(words: &[String], flag_name: &str) -> bool {
    if matches!(
        flag_name,
        "format"
            | "fields"
            | "limit"
            | "cursor"
            | "input-json"
            | "input-file"
            | "input-format"
            | "idempotency-key"
            | "if-match"
            | "instance"
            | "office"
            | "color"
            | "name"
    ) {
        return true;
    }
    let Some((resource, verb)) = resource_and_verb(words) else {
        return false;
    };
    if resource == "hr" && verb == "hire" && flag_name == "bind-workspace" {
        return true;
    }
    org_agent_cli::runtime_table()
        .find(resource, verb)
        .is_some_and(|cmd| cmd.flag_takes_value(flag_name) == Some(true))
}

/// Handles simple hoisted switches (`--json`, `-q`/`--quiet`, `--help`/`-h`/`--schema`/`--version`).
fn hoist_switch(
    arg: &str,
    out: &mut Vec<String>,
    hoisted: &mut HoistedFlags,
) -> Result<bool, CliError> {
    if arg.starts_with("--json=") {
        return Err(CliError::usage(
            "--json is a yes-or-no flag for JSON output and takes no value; pass a JSON object with --input-json <object>",
        ));
    }
    match arg {
        "--json" => hoisted.json = true,
        "-q" | "--quiet" => hoisted.quiet = true,
        "--help" | "-h" | "--schema" | "--version" => {
            hoisted.passthrough_meta = true;
            out.push(arg.to_owned());
        }
        _ => return Ok(false),
    }
    Ok(true)
}

/// Records a `--format` value: `table`/`tsv` are stripped into `hoisted.format` (rejecting
/// conflicting repeated shell-only values), while `org-command` formats (`json`, `yaml`,
/// `compact`, or unknown) stay in `out` for table validation.
fn hoist_format_value(
    val: &str,
    arg: &str,
    out: &mut Vec<String>,
    hoisted: &mut HoistedFlags,
) -> Result<bool, CliError> {
    match OutputFormat::parse(val) {
        Some(fmt @ (OutputFormat::Table | OutputFormat::Tsv)) => {
            check_format_agreement(hoisted.format, Some(fmt))?;
            hoisted.format = Some(fmt);
            Ok(true)
        }
        parsed => {
            hoisted.table_format = true;
            hoisted.table_format_kind = parsed;
            out.push(arg.to_owned());
            Ok(false)
        }
    }
}

/// Handles split `--format <value>`, returning `true` when the next token must be forwarded verbatim.
fn hoist_split_format(
    words: &[String],
    idx: &mut usize,
    arg: &str,
    out: &mut Vec<String>,
    hoisted: &mut HoistedFlags,
) -> Result<bool, CliError> {
    let Some(next) = words.get(*idx) else {
        hoisted.table_format = true;
        out.push(arg.to_owned());
        return Ok(false);
    };
    if hoist_format_value(next, arg, out, hoisted)? {
        *idx += 1;
        return Ok(false);
    }
    Ok(true)
}

/// Classifies one non-value word before `--`, returning `true` if the next word is its value.
fn hoist_single_word(
    words: &[String],
    idx: &mut usize,
    arg: &str,
    out: &mut Vec<String>,
    hoisted: &mut HoistedFlags,
) -> Result<bool, CliError> {
    if hoist_switch(arg, out, hoisted)? {
        return Ok(false);
    }
    if arg == "--format" {
        return hoist_split_format(words, idx, arg, out, hoisted);
    }
    if let Some(val) = arg.strip_prefix("--format=") {
        let _ = hoist_format_value(val, arg, out, hoisted)?;
        return Ok(false);
    }
    let awaiting = arg
        .strip_prefix("--")
        .is_some_and(|flag| !flag.contains('=') && office_flag_takes_value(words, flag));
    out.push(arg.to_owned());
    Ok(awaiting)
}

/// Scans `words` (`<resource> [<verb>] ...`) respecting `--` and value-taking flags, stripping
/// bare `--json`, `-q`/`--quiet`, and shell-only `--format table|tsv` into [`HoistedFlags`].
pub(crate) fn hoist_office_words(
    words: &[String],
) -> Result<(Vec<String>, HoistedFlags), CliError> {
    let mut out = Vec::with_capacity(words.len());
    let mut hoisted = HoistedFlags::default();
    let mut idx = 0;
    let mut after_terminator = false;
    let mut awaiting_value = false;
    while let Some(arg) = words.get(idx) {
        idx += 1;
        if awaiting_value || after_terminator {
            awaiting_value = false;
            out.push(arg.clone());
            continue;
        }
        if arg == "--" {
            after_terminator = true;
            out.push(arg.clone());
            continue;
        }
        awaiting_value = hoist_single_word(words, &mut idx, arg, &mut out, &mut hoisted)?;
    }
    Ok((out, hoisted))
}

pub(crate) fn validate_output_conflict(explicit: &ExplicitOutput) -> Result<(), CliError> {
    if explicit.json && explicit.quiet {
        return Err(CliError::usage(
            "--quiet and --json cannot be used together",
        ));
    }
    if explicit.quiet && explicit.has_format_flag() {
        return Err(CliError::usage(
            "--quiet and --format cannot be used together",
        ));
    }
    if explicit.json && explicit.has_non_json_format() {
        return Err(CliError::usage(
            "--json cannot be combined with a non-json --format",
        ));
    }
    Ok(())
}

fn check_format_agreement(
    first: Option<OutputFormat>,
    second: Option<OutputFormat>,
) -> Result<(), CliError> {
    if let (Some(a), Some(b)) = (first, second) {
        if a != b {
            return Err(CliError::usage(
                "--format is given more than once with conflicting values",
            ));
        }
    }
    Ok(())
}

pub(crate) fn merge_hoisted(
    hoisted: HoistedFlags,
    explicit: &mut ExplicitOutput,
    modes: &mut Modes,
) -> Result<bool, CliError> {
    if hoisted.passthrough_meta {
        modes.ignore_env_format = true;
        return Ok(true);
    }
    check_format_agreement(explicit.format, hoisted.format)?;
    check_format_agreement(explicit.format, hoisted.table_format_kind)?;
    check_format_agreement(hoisted.format, hoisted.table_format_kind)?;
    explicit.json |= hoisted.json;
    explicit.quiet |= hoisted.quiet;
    explicit.table_format |= hoisted.table_format;
    if hoisted.table_format_kind.is_some() {
        explicit.table_format_kind = hoisted.table_format_kind;
    }
    if let Some(fmt) = hoisted.format {
        explicit.format = Some(fmt);
    }
    validate_output_conflict(explicit)?;
    modes.json = explicit.json;
    modes.quiet = explicit.quiet;
    modes.format = explicit.format.or(explicit.table_format_kind);
    modes.ignore_env_format = explicit.has_output_override();
    Ok(false)
}

fn record_local_format(val: &str, found: &mut HoistedFlags) {
    match OutputFormat::parse(val) {
        Some(fmt) => found.format = Some(fmt),
        None => found.table_format = true,
    }
}

pub(crate) fn is_local_agent_value_flag(arg: &str) -> bool {
    matches!(
        arg,
        "--member"
            | "--workspace"
            | "--ttl"
            | "--label"
            | "--session"
            | "--limit"
            | "--history-limit"
            | "--name"
            | "--instance"
            | "--office"
            | "--color"
    )
}

pub(crate) fn is_local_repo_value_flag(arg: &str) -> bool {
    matches!(
        arg,
        "--repo" | "--username" | "--token-file" | "--name" | "--instance" | "--office" | "--color"
    )
}

/// Scans `args` of a local clap verb for explicit output/help flags without modifying `args`,
/// so `-q`, `--json`, or `--format` cleanly overrides `AGENT_OS_FORMAT`.
pub(crate) fn scan_local_flags(args: &[String], is_value_flag: fn(&str) -> bool) -> HoistedFlags {
    let mut found = HoistedFlags::default();
    let mut idx = 1;
    while let Some(arg) = args.get(idx) {
        idx += 1;
        if arg == "--" {
            break;
        }
        if let Some(val) = arg.strip_prefix("--format=") {
            record_local_format(val, &mut found);
            continue;
        }
        match arg.as_str() {
            "--help" | "-h" => found.passthrough_meta = true,
            "--json" => found.json = true,
            "-q" | "--quiet" => found.quiet = true,
            "--format" => match args.get(idx) {
                Some(val) => {
                    idx += 1;
                    record_local_format(val, &mut found);
                }
                None => found.table_format = true,
            },
            other if is_value_flag(other) => idx += 1,
            _ => {}
        }
    }
    found
}

/// Injects `--format yaml|compact` after the command path of an office command when `ctx` resolved
/// to YAML or Compact (via `--format` before the subcommand or `AGENT_OS_FORMAT`), without
/// touching `--help`, `--schema`, `--version`, or incomplete command paths.
pub(crate) fn apply_office_output_format(
    mut words: Vec<String>,
    explicit: &ExplicitOutput,
    passthrough_meta: bool,
    ctx: &ExecutionContext,
) -> Vec<String> {
    if passthrough_meta || explicit.table_format || ctx.modes().quiet {
        return words;
    }
    let path_len = command_path_words(&words);
    if words.len() < path_len {
        return words;
    }
    let fmt = match ctx.output_format() {
        OutputFormat::Yaml => Some("yaml"),
        OutputFormat::Compact => Some("compact"),
        OutputFormat::Json | OutputFormat::Tsv | OutputFormat::Table => None,
    };
    if let Some(fmt) = fmt {
        words.splice(path_len..path_len, ["--format".to_owned(), fmt.to_owned()]);
    }
    words
}
