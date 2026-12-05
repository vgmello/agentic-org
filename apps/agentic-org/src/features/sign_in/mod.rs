//! `agentic-org sign-in` (A5 / FC-173 / SIGN-40 / SES-8): browser-approved terminal sign-in
//! with optional `-- <command...>`, and the office resources (`task`, `msg`, `who`, ...) that
//! run over the approved, grant-bound office channel.

mod hr_bind;
mod login;
pub(crate) mod office_proxy;
pub(crate) mod remote;
mod render;
mod selectors;

use clap::Args;
use clap_complete::engine::ArgValueCompleter;

pub(crate) use login::run;

/// Where the host's sign-in writes its one-time browser approval link: standard error, in
/// every mode. That link is the only text written there, and only when the host needs a
/// person to approve this terminal (`session.local` refused), so an already signed-in run
/// writes nothing, `--json` and `-q` included. It is never suppressed: under `--json` or `-q`
/// the command would otherwise wait for an approval nobody can see.
fn approval_link_stream() -> std::io::Stderr {
    std::io::stderr()
}

use crate::args::InstanceArgs;
use crate::completers;

const EXAMPLES: &str = "Examples:
  agentic-org sign-in
  agentic-org sign-in --server https://example.internal --tls-pin <fingerprint> --login alex
  agentic-org sign-in --office <office-id>
  agentic-org sign-in -- task list --status open
  agentic-org sign-in --name lab -- msg inbox --format compact";

#[derive(Args, Debug)]
#[command(after_help = EXAMPLES)]
pub(crate) struct SignInArgs {
    #[command(flatten)]
    instance: InstanceArgs,
    /// Remote web server origin (HTTPS requires an explicit certificate fingerprint)
    #[arg(long, value_name = "ORIGIN")]
    pub(crate) server: Option<String>,
    /// SHA-256 fingerprint of the remote server's leaf certificate
    #[arg(long, value_name = "FINGERPRINT")]
    pub(super) tls_pin: Option<String>,
    /// Human account login for remote sign-in
    #[arg(long)]
    pub(super) login: Option<String>,
    /// Read the remote password from stdin, never from argv
    #[arg(long)]
    pub(super) password_stdin: bool,
    /// The office to sign in to [default: AGENTIC_ORG_OFFICE, agentic-org.toml, the saved
    /// context, then the host's choice]
    #[arg(long, value_name = "OFFICE_ID", add = ArgValueCompleter::new(completers::offices))]
    office: Option<String>,
    /// One office command to run once signed in (after `--`)
    #[arg(last = true, value_name = "COMMAND")]
    command: Vec<String>,
}

impl SignInArgs {
    pub(crate) fn merge_remote_options(
        &mut self,
        server: Option<String>,
        tls_pin: Option<String>,
    ) -> Result<(), crate::error::CliError> {
        if server.is_some() && self.server.is_some() || tls_pin.is_some() && self.tls_pin.is_some()
        {
            return Err(crate::error::CliError::usage(
                "Remote selector is given more than once",
            ));
        }
        self.server = self.server.take().or(server);
        self.tls_pin = self.tls_pin.take().or(tls_pin);
        if self.server.is_none()
            && (self.login.is_some() || self.password_stdin || self.tls_pin.is_some())
        {
            return Err(crate::error::CliError::usage(
                "--login, --password-stdin and --tls-pin require --server",
            ));
        }
        Ok(())
    }

    pub(crate) fn instance_name(&self) -> Option<&str> {
        self.instance.name.as_deref()
    }

    pub(crate) fn office_id(&self) -> Option<&str> {
        self.office.as_deref()
    }

    pub(crate) fn command(&self) -> &[String] {
        &self.command
    }

    pub(crate) fn command_mut(&mut self) -> &mut Vec<String> {
        &mut self.command
    }
}
