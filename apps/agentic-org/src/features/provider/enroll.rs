//! `provider enroll` (`TASK-424`): enroll a provider credential into this office's vault via
//! echo-off terminal prompt, bounded stdin, or interactive browser/device flow — never via argv
//! or environment variables.

use std::io::{IsTerminal, Read};

use clap::Args;
use clap_complete::engine::ArgValueCompleter;
use org_cli_shell::context::ExecutionContext;
use org_cli_shell::files::ReadRefusal;
use org_host::human::SecretEntryError;
use org_host_setup::{EnrollSecretSource, HostCliError, ProviderEnrollInput};
use serde_json::json;
use zeroize::Zeroizing;

use crate::args::{InstanceArgs, LoginArgs, OrgArg};
use crate::completers;
use crate::error::CliError;
use crate::selection;
use crate::view::{self, column, Column, Show};

pub(super) const EXAMPLES: &str = "Examples:\n  \
agentic-org provider enroll --connection claude-team\n  \
agentic-org provider enroll --connection agy-main --office <office-id>\n  \
printf '%s\\n' \"$CREDENTIAL\" | agentic-org provider enroll --connection claude-team --json";

/// Bounded stdin read limit for piped credentials (vault code cap is 1024 ASCII bytes; 4 KiB
/// allows surrounding whitespace while rejecting unbounded streams before hitting the office).
const MAX_ENROLL_STDIN_BYTES: u64 = 4 * 1024;

#[derive(Args, Debug)]
pub(crate) struct EnrollArgs {
    /// The provider connection key or ID to enroll credentials for
    #[arg(long, value_name = "KEY_OR_ID")]
    pub(super) connection: String,
    /// The office whose vault stores the wrapped credential [default: this host's office]
    #[arg(long, value_name = "OFFICE_ID", add = ArgValueCompleter::new(completers::offices))]
    pub(super) office: Option<String>,
    #[command(flatten)]
    pub(super) org: OrgArg,
    #[command(flatten)]
    pub(super) instance: InstanceArgs,
    #[command(flatten)]
    pub(super) login: LoginArgs,
}

const FIELDS: [Column; 8] = [
    column("connection_id", "connection_id", Show::Id),
    column("connection_key", "connection_key", Show::Plain),
    column("provider", "provider", Show::Plain),
    column("office_id", "office_id", Show::Id),
    column("enrolled", "enrolled", Show::Plain),
    column("enrolled_at", "enrolled_at", Show::Dim),
    column("expires_at", "expires_at", Show::Dim),
    column("account_hint", "account_hint", Show::Plain),
];

fn read_stdin_secret(stdin: &mut dyn Read) -> Result<Zeroizing<String>, CliError> {
    let mut raw = Vec::new();
    let read = org_cli_shell::files::read_bounded_into(stdin, MAX_ENROLL_STDIN_BYTES, &mut raw);
    if let Err(refusal) = read {
        org_proto::zero_bytes(&mut raw);
        return Err(match refusal {
            ReadRefusal::TooLarge { .. } => {
                CliError::usage("provider credential on stdin exceeds 4 KiB")
            }
            ReadRefusal::NotRegular => CliError::usage("provider credential input is not readable"),
            ReadRefusal::Io(err) => {
                CliError::failed("cli::io", format!("cannot read provider credential: {err}"))
            }
        });
    }
    let parsed = std::str::from_utf8(&raw)
        .map_err(|_| CliError::usage("provider credential must be valid UTF-8"))
        .and_then(|text| {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Err(CliError::usage("provider credential cannot be empty"))
            } else {
                Ok(Zeroizing::new(trimmed.to_owned()))
            }
        });
    org_proto::zero_bytes(&mut raw);
    parsed
}

fn ask_terminal_secret(label: &str) -> Result<Zeroizing<String>, HostCliError> {
    org_host::human::terminal_secret(label).map_err(|error| match error {
        SecretEntryError::Cancelled => HostCliError::cancelled(),
        SecretEntryError::Unavailable(why) => {
            HostCliError::usage(format!("the credential could not be read: {why}"))
                .with_help("pipe the credential on stdin or run in an interactive terminal")
        }
    })
}

pub(super) fn run(
    args: EnrollArgs,
    remote: &crate::host::RemoteFlags,
    ctx: &mut ExecutionContext,
) -> Result<(), CliError> {
    let connection = args.connection.trim();
    if connection.is_empty() {
        return Err(CliError::usage(
            "provider connection key or ID cannot be empty",
        ));
    }
    let target = selection::select(args.instance.name.as_deref(), args.office.as_deref())?;
    let input = ProviderEnrollInput {
        org_id: args.org.org.as_deref(),
        office_id: target.office(),
        connection,
    };
    if ctx.modes().dry_run {
        let plan = json!({
            "action": "provider_enroll",
            "connection": input.connection,
            "office_id": input.office_id,
            "org_id": input.org_id,
        });
        let summary = format!(
            "would enroll credentials for provider connection {} on this office",
            input.connection
        );
        return Ok(ctx.render_dry_run(&summary, &plan)?);
    }

    let auth = remote.auth(
        args.login.login.as_deref(),
        args.instance.name.is_some(),
        ctx,
    );
    let mut prompt_out = std::io::stderr();
    let enrolled = if !std::io::stdin().is_terminal() {
        let secret = read_stdin_secret(&mut std::io::stdin().lock())?;
        org_host_setup::provider_enroll(
            target.instance(),
            &auth,
            &input,
            EnrollSecretSource::Stdin(secret),
            &mut prompt_out,
        )?
    } else if ctx.can_prompt() {
        let mut ask = ask_terminal_secret;
        org_host_setup::provider_enroll(
            target.instance(),
            &auth,
            &input,
            EnrollSecretSource::Terminal(&mut ask),
            &mut prompt_out,
        )?
    } else {
        let why = if ctx.modes().no_input {
            "--no-input is on"
        } else {
            "no terminal prompt is allowed (--json or --quiet)"
        };
        org_host_setup::provider_enroll(
            target.instance(),
            &auth,
            &input,
            EnrollSecretSource::Unavailable(why),
            &mut prompt_out,
        )?
    };

    let json = view::json(&enrolled)?;
    view::detail(ctx, &json, &json, "connection_id", &FIELDS)?;
    ctx.success(&format!(
        "Enrolled credential for provider connection {} ({}).",
        enrolled.connection_key, enrolled.connection_id
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use clap::Parser;

    use super::{read_stdin_secret, MAX_ENROLL_STDIN_BYTES};
    use crate::cli::Cli;

    #[test]
    fn clap_requires_connection_rejects_secret_flags_and_marks_reads_a_secret() {
        let parsed = Cli::try_parse_from([
            "agentic-org",
            "provider",
            "enroll",
            "--connection",
            "agy-main",
        ])
        .expect("provider enroll parses");
        assert!(parsed.command.as_ref().unwrap().reads_a_secret());

        // Secrets must never be accepted via CLI flags.
        for bad in ["--secret", "--token", "--code", "--api-key"] {
            assert!(
                Cli::try_parse_from([
                    "agentic-org",
                    "provider",
                    "enroll",
                    "--connection",
                    "agy-main",
                    bad,
                    "leaked-secret",
                ])
                .is_err(),
                "flag `{bad}` must be rejected"
            );
        }
        assert!(
            Cli::try_parse_from(["agentic-org", "provider", "enroll"]).is_err(),
            "--connection is required"
        );
    }

    #[test]
    fn stdin_secret_reader_trims_valid_input_and_rejects_empty_invalid_or_oversized() {
        let secret = "sk-live-test-token-9999";
        let got = read_stdin_secret(&mut Cursor::new(format!("  {secret}\r\n"))).unwrap();
        assert_eq!(got.as_str(), secret);

        assert!(read_stdin_secret(&mut Cursor::new("   \n\t ")).is_err());
        assert!(read_stdin_secret(&mut Cursor::new([0xffu8, 0xfe])).is_err());

        let oversized = vec![b'a'; (MAX_ENROLL_STDIN_BYTES as usize) + 1];
        let err = read_stdin_secret(&mut Cursor::new(oversized)).unwrap_err();
        assert!(!format!("{err}").contains("aaaa"));
    }
}
