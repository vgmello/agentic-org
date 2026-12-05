//! Reads a command line against the table: `<resource> <verb>`, named flags, no positional
//! argument. It knows no command by name; everything about a command comes from its row.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::help;
use crate::office::{Request, Sources};
use crate::row::{common_option, Command, Field, IfMatch, Kind, Type};
use crate::shape::{self, FieldPath};
use crate::table::CommandTable;

/// The default page of a list, and the largest.
pub const DEFAULT_LIMIT: u32 = 20;
pub const MAX_LIMIT: u32 = 200;
const MAX_KEY_LEN: usize = 64;
/// The most a command reads from `--input-file` or `--stdin` as text or JSON, and the longest
/// `--input-json` value: 1 MiB.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;
/// The most a command reads with `--input-format yaml`: the bound of the YAML reader, 64 KiB.
pub const MAX_YAML_INPUT_BYTES: usize = org_docs::MAX_FRONT_MATTER_BYTES;
/// Environment variable selecting the default output format across `agent-os` and `agentic-org`.
pub const OUTPUT_FORMAT_ENV: &str = "AGENT_OS_FORMAT";

/// Whether `key` is an idempotency key. The format is a lowercase hyphenated UUIDv7; this check only
/// bounds it to 1 to 64 letters, digits and hyphens.
pub(crate) fn is_key(key: &str) -> bool {
    (1..=MAX_KEY_LEN).contains(&key.len())
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// How the answer is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Yaml,
    Compact,
}

impl Format {
    /// Parses a format word (case-insensitive, surrounding whitespace ignored).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "json" => Some(Self::Json),
            "yaml" => Some(Self::Yaml),
            "compact" => Some(Self::Compact),
            _ => None,
        }
    }
}

/// Parses `AGENT_OS_FORMAT` for `org-command` (`json`, `yaml`, or `compact`, case-insensitive).
/// Empty or whitespace-only values are treated as unset (`Ok(None)`).
pub fn parse_env_format(raw: &str) -> Result<Option<Format>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    Format::parse(trimmed)
        .map(Some)
        .ok_or_else(|| format!("{OUTPUT_FORMAT_ENV} is json, yaml or compact, not `{trimmed}`."))
}

/// A command line that could not be read: `invalid_request`, exit code 2.
#[derive(Debug)]
pub(crate) struct Usage {
    pub(crate) message: String,
    pub(crate) hint: String,
}

pub(crate) struct Invocation {
    pub(crate) request: Request,
    pub(crate) format: Format,
    pub(crate) fields: Option<Vec<FieldPath>>,
}

pub(crate) enum Parsed {
    Help(String),
    Schema(&'static Command, Format),
    Call(Box<Invocation>),
}

/// Consumes one explicit JSON output option at the current option boundary.
pub fn after_json_option(args: &[String]) -> Option<&[String]> {
    match args {
        [flag, rest @ ..] if flag == "--json" || flag == "--format=json" => Some(rest),
        [flag, value, rest @ ..] if flag == "--format" && value == "json" => Some(rest),
        _ => None,
    }
}

/// Strips a leading `--json` switch before `<resource> <verb>` (e.g. `agent-os --json task list`).
fn strip_leading_json<'a>(
    table: &CommandTable,
    program: &str,
    args: &'a [String],
) -> Result<(bool, &'a [String]), Usage> {
    let mut leading_json = false;
    let mut rest = args;
    while let Some(first) = rest.first() {
        if let Some(tail) = after_json_option(rest) {
            if leading_json {
                return Err(Usage {
                    message: "--json is given twice.".into(),
                    hint: help::resources_hint(table, program),
                });
            }
            leading_json = true;
            rest = tail;
        } else if first.starts_with("--json=") {
            return Err(Usage {
                message: "--json is a yes-or-no flag for JSON output and takes no value; pass a JSON object with --input-json <object>.".into(),
                hint: help::resources_hint(table, program),
            });
        } else {
            break;
        }
    }
    Ok((leading_json, rest))
}

pub(crate) fn parse(
    table: &CommandTable,
    program: &str,
    args: &[String],
    sources: &mut dyn Sources,
    env_format: Option<&str>,
) -> Result<Parsed, Usage> {
    let usage = |message: String, hint: String| Usage { message, hint };
    let (leading_json, args) = strip_leading_json(table, program, args)?;
    // A shorthand is read as the command it stands for, whatever follows it.
    let args = table.expand(args);
    let args = args.as_ref();
    let Some(resource) = args.first() else {
        return Err(usage(
            "No command was given.".into(),
            help::resources_hint(table, program),
        ));
    };
    if is_help(resource) {
        return Ok(Parsed::Help(help::top(table, program)));
    }
    if table.verbs(resource).is_empty() {
        return Err(usage(
            format!("`{resource}` is not a resource. A command is `{program} <resource> <verb>`."),
            help::resources_hint(table, program),
        ));
    }
    let verb = match args.get(1) {
        Some(verb) if is_help(verb) => {
            return Ok(Parsed::Help(help::resource(table, program, resource)))
        }
        Some(verb) => verb,
        None => {
            return Err(usage(
                format!("`{resource}` needs a verb."),
                help::verbs_hint(table, program, resource),
            ))
        }
    };
    let Some(command) = table.find(resource, verb) else {
        return Err(usage(
            format!("`{resource} {verb}` is not a command."),
            help::verbs_hint(table, program, resource),
        ));
    };
    let rest = &args[2..];
    // A caller that asked for help gets it, whatever else is wrong with the line.
    if asks_for_help(command, rest) {
        return Ok(Parsed::Help(help::command(program, command)));
    }
    let mut read = || -> Result<Parsed, Problem> {
        let scanned = scan(command, rest)?;
        if leading_json && scanned.options.contains_key("json") {
            return Err(Problem::from("--json is given twice.".to_owned()));
        }
        let format = scanned.format(leading_json, env_format)?;
        if scanned.options.contains_key("schema") {
            return Ok(Parsed::Schema(command, format));
        }
        let fields = scanned
            .option("fields")
            .map(|text| shape::field_paths(command, text))
            .transpose()?;
        let roots = field_roots(fields.as_deref());
        let request = build(table, program, command, &scanned, sources, roots)?;
        Ok(Parsed::Call(Box::new(Invocation {
            request,
            format,
            fields,
        })))
    };
    match read() {
        Ok(parsed) => Ok(parsed),
        Err(problem) => {
            let flags = help::flags_hint(program, command);
            let hint = match problem.meant {
                Some(meant) => format!("{meant} {flags}"),
                None => flags,
            };
            Err(usage(problem.message, hint))
        }
    }
}

/// Whether `arg` asks for help: `--help`, or its short form `-h`.
pub(crate) fn is_help(arg: &str) -> bool {
    arg == "--help" || arg == "-h"
}

/// Whether `--help` (or `-h`) is written where a flag is read. The scan is tolerant: it stops
/// at nothing, so help is found on a line that is otherwise wrong. It skips the value of every
/// flag it knows takes one, so `--body --help` gives the body the text `--help` and is not a
/// request for help.
fn asks_for_help(command: &Command, rest: &[String]) -> bool {
    let mut at = 0;
    while let Some(arg) = rest.get(at) {
        at += 1;
        if is_help(arg) {
            return true;
        }
        let Some(name) = arg.strip_prefix("--") else {
            continue;
        };
        // `--name=value` is no flag's name, so nothing is skipped after it.
        if command.flag_takes_value(name) == Some(true) {
            at += 1;
        }
    }
    false
}

/// Why a command's flags could not be read, and what to do first: the flag that was probably
/// meant, or the limit that was passed. The hint then lists the command's flags.
struct Problem {
    message: String,
    meant: Option<String>,
}

impl From<String> for Problem {
    fn from(message: String) -> Self {
        Self {
            message,
            meant: None,
        }
    }
}

/// The flags of a command line, as written: nothing converted, nothing read.
struct Scanned {
    /// The common options given; a yes-or-no option has an empty value.
    options: BTreeMap<&'static str, String>,
    /// The input flags given, each with its values in the order written.
    fields: Vec<(&'static Field, Vec<String>)>,
}

impl Scanned {
    fn option(&self, name: &str) -> Option<&str> {
        self.options.get(name).map(String::as_str)
    }

    fn format(&self, leading_json: bool, env_format: Option<&str>) -> Result<Format, String> {
        let has_json = leading_json || self.options.contains_key("json");
        match (has_json, self.option("format")) {
            (true, None | Some("json")) => Ok(Format::Json),
            (true, Some(other)) => Err(format!(
                "--json cannot be combined with --format `{other}`."
            )),
            (false, Some("json")) => Ok(Format::Json),
            (false, Some("yaml")) => Ok(Format::Yaml),
            (false, Some("compact")) => Ok(Format::Compact),
            (false, Some(other)) => {
                Err(format!("--format is json, yaml or compact, not `{other}`."))
            }
            (false, None) => match env_format {
                Some(raw) => Ok(parse_env_format(raw)?.unwrap_or(Format::Json)),
                None => Ok(Format::Json),
            },
        }
    }
}

fn unknown_flag(command: &Command, name: &str, value: Option<&str>) -> Problem {
    let mut message = format!("--{name} is not a flag of `{}`.", command.name());
    if let Some(value) = value {
        let mut candidates = command
            .input
            .iter()
            .filter(|field| matches!(field.ty, Type::Enum(values) if values.contains(&value)));
        if let (Some(field), None) = (candidates.next(), candidates.next()) {
            message.push_str(&format!(" Did you mean --{}?", field.flag()));
        }
    }
    Problem::from(message)
}

fn scan(command: &'static Command, rest: &[String]) -> Result<Scanned, Problem> {
    let mut scanned = Scanned {
        options: BTreeMap::new(),
        fields: Vec::new(),
    };
    let mut at = 0;
    while let Some(arg) = rest.get(at) {
        at += 1;
        let Some(body) = arg.strip_prefix("--").filter(|body| !body.is_empty()) else {
            return Err(positional(command, arg));
        };
        let (name, inline) = match body.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (body, None),
        };
        let option = common_option(name);
        let field = command.input.iter().find(|field| field.flag() == name);
        let takes_value = match (option, field) {
            (Some(option), _) if !option.applies.to(command) => {
                return Err(Problem::from(format!(
                    "--{name} is for {}, and `{}` is not one.",
                    option.applies.who(),
                    command.name()
                )))
            }
            (Some(option), _) => option.value.is_some(),
            (None, Some(field)) if !field.is_flag() => {
                return Err(Problem::from(format!(
                    "`{}` has structure and is not a flag. Give it in --input-json, or in a file with --input-format json or yaml.",
                    field.name
                )))
            }
            (None, Some(field)) => field.ty != Type::Boolean,
            (None, None) => {
                let value = inline.or_else(|| rest.get(at).map(String::as_str));
                return Err(unknown_flag(command, name, value));
            }
        };
        let value = match (takes_value, inline) {
            (true, Some(value)) => value.to_owned(),
            (true, None) => {
                let value = rest
                    .get(at)
                    .ok_or_else(|| format!("--{name} needs a value."))?;
                at += 1;
                value.clone()
            }
            (false, Some(_)) if name == "json" => {
                return Err(Problem::from(
                    "--json is a yes-or-no flag for JSON output and takes no value; pass a JSON object with --input-json <object>."
                        .to_owned(),
                ))
            }
            (false, Some(_)) => {
                return Err(Problem::from(format!(
                    "--{name} is a yes-or-no flag and takes no value."
                )))
            }
            (false, None) => String::new(),
        };
        match (option, field) {
            (Some(option), _) => {
                if scanned.options.insert(option.name, value).is_some() {
                    return Err(Problem::from(format!("--{name} is given twice.")));
                }
            }
            (None, Some(field)) => match scanned
                .fields
                .iter_mut()
                .find(|(seen, _)| seen.name == field.name)
            {
                Some((_, values)) => values.push(value),
                None => scanned.fields.push((field, vec![value])),
            },
            (None, None) => unreachable!("an unknown flag was refused above"),
        }
    }
    Ok(scanned)
}

fn positional(command: &Command, word: &str) -> Problem {
    let guess = command
        .content_field
        .and_then(|name| command.input_field(name))
        .or_else(|| {
            command
                .input
                .iter()
                .find(|field| field.required && field.is_flag())
        })
        .or_else(|| command.input.iter().find(|field| field.is_flag()))
        .filter(|field| field.ty != Type::Boolean);
    Problem {
        message: format!("`{word}` is a bare word. Every value is given with a named flag."),
        meant: guess.map(|field| {
            format!(
                "Did you mean --{} {}?",
                field.flag(),
                Value::String(word.to_owned())
            )
        }),
    }
}

/// The value of one input flag, from what was written for it.
fn flag_value(field: &Field, written: &[String]) -> Result<Value, String> {
    let flag = field.flag();
    let one = |ty: &Type, text: &str| -> Result<Value, String> {
        match ty {
            // The same range as an integer in `--input-json`: an `i64`, or a `u64` above it.
            Type::Integer => text
                .parse::<i64>()
                .map(Value::from)
                .or_else(|_| text.parse::<u64>().map(Value::from))
                .map_err(|_| format!("--{flag} takes a whole number, not `{text}`.")),
            Type::Enum(words) if !words.contains(&text) => Err(format!(
                "--{flag} is one of {}, not `{text}`.",
                words.join(", ")
            )),
            _ => Ok(Value::String(text.to_owned())),
        }
    };
    match (&field.ty, written) {
        (Type::List(inner), _) => written
            .iter()
            .map(|text| one(inner, text))
            .collect::<Result<Vec<_>, _>>()
            .map(Value::Array),
        (_, [_, _, ..]) => Err(format!("--{flag} is given twice.")),
        (Type::Boolean, _) => Ok(Value::Bool(true)),
        (ty, [text]) => one(ty, text),
        (_, []) => unreachable!("a scanned flag has a value"),
    }
}

/// Adds `from` to the input. A field given two ways with different values is refused.
fn merge(
    input: &mut Map<String, Value>,
    from: Map<String, Value>,
    source: &str,
) -> Result<(), String> {
    for (name, value) in from {
        match input.get(&name) {
            Some(given) if *given != value => {
                return Err(format!(
                    "`{name}` is given twice with different values: once before, and in {source}."
                ))
            }
            Some(_) => {}
            None => {
                input.insert(name, value);
            }
        }
    }
    Ok(())
}

fn json_object(text: &str, source: &str) -> Result<Map<String, Value>, String> {
    match serde_json::from_str(text) {
        Ok(Value::Object(object)) => match duplicate_key(text) {
            Some(key) => Err(format!(
                "{source} gives `{key}` twice in one object. Give each field once."
            )),
            None => Ok(object),
        },
        Ok(_) => Err(format!("{source} must be one JSON object.")),
        Err(error) => Err(format!("{source} is not JSON: {error}.")),
    }
}

/// The first key that one object of `text` holds twice, at any depth. `text` is JSON that
/// `serde_json` has already read, which keeps the last of two equal keys and says nothing. Two
/// keys are equal when they are the same text once their escapes are read.
fn duplicate_key(text: &str) -> Option<String> {
    enum Open {
        Object {
            keys: BTreeSet<String>,
            key_next: bool,
        },
        Array,
    }
    let bytes = text.as_bytes();
    let mut open: Vec<Open> = Vec::new();
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        match byte {
            b'{' => open.push(Open::Object {
                keys: BTreeSet::new(),
                key_next: true,
            }),
            b'[' => open.push(Open::Array),
            b'}' | b']' => {
                open.pop();
            }
            b',' => {
                if let Some(Open::Object { key_next, .. }) = open.last_mut() {
                    *key_next = true;
                }
            }
            b'"' => {
                let start = at;
                at += 1;
                // A byte of a character longer than one byte is never a quote or a backslash.
                while *bytes.get(at)? != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                if let Some(Open::Object { keys, key_next }) = open.last_mut() {
                    if *key_next {
                        *key_next = false;
                        let key: String = serde_json::from_str(text.get(start..=at)?).ok()?;
                        if keys.contains(&key) {
                            return Some(key);
                        }
                        keys.insert(key);
                    }
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// Reads one YAML mapping with the limits of `org-docs`: 64 KiB, one document, no anchor, alias,
/// tag or merge key, no key twice.
fn yaml_object(text: &str, source: &str) -> Result<Map<String, Value>, String> {
    use org_docs::Reason;
    let error = match org_docs::parse_mapping(text) {
        Ok(object) => return Ok(object),
        Err(error) => error,
    };
    let what = match &error.reason {
        Reason::Syntax(text) => format!("it is not YAML ({text})"),
        Reason::NotAMapping => "it is not one mapping of names to values".to_owned(),
        Reason::TooLarge => "it is over 64 KiB".to_owned(),
        Reason::Alias | Reason::Anchor => "an anchor or an alias is not read".to_owned(),
        Reason::Tag => "a tag is not read".to_owned(),
        Reason::MergeKey => "a `<<` merge key is not read".to_owned(),
        Reason::DuplicateKey => "the name is given twice".to_owned(),
        Reason::NonStringKey => "a name is not text".to_owned(),
        Reason::TooDeep => "it is nested too deep".to_owned(),
        Reason::TooManyEvents => "it holds too many values".to_owned(),
        Reason::MultipleDocuments => "it holds more than one document".to_owned(),
        Reason::BadNumber => "a number is out of range".to_owned(),
        Reason::Unclosed => "it is not closed".to_owned(),
    };
    Err(if error.field.is_empty() {
        format!("{source} is not a YAML object: {what}.")
    } else {
        format!(
            "{source} is not a YAML object: at `{}`, {what}.",
            error.field
        )
    })
}

/// An input over its limit: `invalid_request`, with the limits as what to do first.
fn too_long(source: &str, limit: usize) -> Problem {
    Problem {
        message: format!("{source} is longer than the {limit} bytes a command reads."),
        meant: Some(format!(
            "Give less: text and JSON are at most 1 MiB ({MAX_INPUT_BYTES} bytes), YAML at most 64 KiB ({MAX_YAML_INPUT_BYTES} bytes)."
        )),
    }
}

/// Deduplicated top-level field roots extracted from parsed `--fields` paths (`TASK-90`).
fn field_roots(paths: Option<&[FieldPath]>) -> Option<Vec<String>> {
    let paths = paths?;
    let mut roots = Vec::with_capacity(paths.len());
    for path in paths {
        if let Some(root) = path.first() {
            if !roots.contains(root) {
                roots.push(root.clone());
            }
        }
    }
    Some(roots)
}

fn build(
    table: &CommandTable,
    program: &str,
    command: &'static Command,
    scanned: &Scanned,
    sources: &mut dyn Sources,
    fields: Option<Vec<String>>,
) -> Result<Request, Problem> {
    let mut input = Map::new();
    for (field, written) in &scanned.fields {
        input.insert(field.name.to_owned(), flag_value(field, written)?);
    }
    if let Some(text) = scanned.option("input-json") {
        if text.len() > MAX_INPUT_BYTES {
            return Err(too_long("--input-json", MAX_INPUT_BYTES));
        }
        let mut object = json_object(text, "--input-json")?;
        shape::normalize(command.input, &mut object);
        merge(&mut input, object, "--input-json")?;
    }
    let input_format = scanned.option("input-format");
    if !matches!(input_format, None | Some("text" | "json" | "yaml")) {
        return Err(Problem::from(
            "--input-format is text, json or yaml.".to_owned(),
        ));
    }
    let from_stdin = scanned.options.contains_key("stdin");
    let source = match (scanned.option("input-file"), from_stdin) {
        (Some(_), true) => {
            return Err(Problem::from(
                "--input-file and --stdin cannot be given together.".to_owned(),
            ))
        }
        (Some(_), false) => Some("--input-file"),
        (None, true) => Some("--stdin"),
        (None, false) if input_format.is_some() => {
            return Err(Problem::from(
                "--input-format needs --input-file or --stdin.".to_owned(),
            ))
        }
        (None, false) => None,
    };
    if let Some(source) = source {
        let whole_input = matches!(input_format, Some("json" | "yaml"));
        // Refused before anything is read: a command with no content field reads no content.
        let content_field = match (whole_input, command.content_field) {
            (false, None) => {
                return Err(Problem::from(format!(
                    "`{}` has no content field, so {source} needs --input-format json or yaml.",
                    command.name()
                )))
            }
            (_, field) => field,
        };
        // The source reads no more than one byte over the limit, whatever it is given.
        let limit = match input_format {
            Some("yaml") => MAX_YAML_INPUT_BYTES,
            _ => MAX_INPUT_BYTES,
        };
        let bytes = match scanned.option("input-file") {
            Some(path) => sources.file(path, limit),
            None => sources.stdin(limit),
        }
        .map_err(|error| format!("{source} could not be read: {}.", error.kind()))?;
        if bytes.len() > limit {
            return Err(too_long(source, limit));
        }
        let text = String::from_utf8(bytes).map_err(|_| format!("{source} is not valid UTF-8."))?;
        let mut object = match (input_format, content_field) {
            (Some("json"), _) => json_object(&text, source)?,
            (Some("yaml"), _) => yaml_object(&text, source)?,
            (_, Some(name)) => Map::from_iter([(name.to_owned(), Value::String(text))]),
            (_, None) => unreachable!("refused above"),
        };
        shape::normalize(command.input, &mut object);
        merge(&mut input, object, source)?;
    }
    shape::validate(command.input, &input)
        .map_err(|problem| format!("The input is not valid: {problem}."))?;

    let limit = match (command.kind, scanned.option("limit")) {
        (Kind::List, None) => Some(DEFAULT_LIMIT),
        (_, None) => None,
        (_, Some(text)) => match text.parse::<u32>() {
            Ok(limit) if (1..=MAX_LIMIT).contains(&limit) => Some(limit),
            _ => {
                return Err(Problem::from(format!(
                    "--limit is a number from 1 to {MAX_LIMIT}, not `{text}`."
                )))
            }
        },
    };
    let cursor = scanned.option("cursor").map(str::to_owned);
    if cursor.as_deref() == Some("") {
        return Err(Problem::from(
            "--cursor is empty. Give meta.next_cursor of the page before.".to_owned(),
        ));
    }
    let dry_run = scanned.options.contains_key("dry-run");
    let idempotency_key = scanned.option("idempotency-key").map(str::to_owned);
    if let Some(key) = &idempotency_key {
        if dry_run {
            return Err(Problem::from(
                "A dry run changes nothing, so it takes no --idempotency-key.".to_owned(),
            ));
        }
        if !is_key(key) {
            return Err(Problem::from(
                "--idempotency-key is a lowercase hyphenated UUIDv7.".to_owned(),
            ));
        }
    }
    let if_match = match scanned.option("if-match") {
        Some(text) => Some(
            text.parse::<u64>()
                .map_err(|_| format!("--if-match is a revision number, not `{text}`."))?,
        ),
        None if command.if_match() == IfMatch::Required => {
            return Err(Problem {
                message: "--if-match is required: give the revision you last read.".to_owned(),
                meant: table.if_match_read_hint(Some(program), command),
            })
        }
        None => None,
    };
    Ok(Request {
        command,
        input,
        limit,
        cursor,
        dry_run,
        idempotency_key,
        if_match,
        durable: scanned.options.contains_key("durable"),
        fields,
    })
}
