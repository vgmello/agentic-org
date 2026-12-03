//! `agentic-org domain doctor`: read-only local-domain ingress diagnostics.

use clap::Args;
use org_cli_shell::context::ExecutionContext;
use org_cli_shell::output::{Cell, ListView, Row, Style, Table};
use org_cli_shell::terminal::sanitize;

use crate::args::InstanceArgs;
use crate::error::CliError;
use crate::selection;

#[derive(Args, Debug)]
pub(super) struct DoctorArgs {
    /// The service user whose instance root checks (when run via root without sudo)
    #[arg(long, value_name = "USER")]
    user: Option<String>,
    #[command(flatten)]
    instance: InstanceArgs,
}

pub(super) fn run(args: DoctorArgs, ctx: &mut ExecutionContext) -> Result<(), CliError> {
    let target = selection::select(args.instance.name.as_deref(), None)?;
    let report = org_host_setup::domain_doctor(target.instance(), args.user.as_deref())?;

    let json = serde_json::to_value(&report)
        .map_err(|err| CliError::failed("cli::encode", err.to_string()))?;
    if ctx.modes().json {
        ctx.write_json(&json)?;
    } else if ctx.modes().quiet {
        let mut out = String::new();
        for check in &report.checks {
            if !check.ok {
                out.push_str(&sanitize(&check.name));
                out.push('\n');
            }
        }
        if !out.is_empty() {
            ctx.out(&out)?;
        }
    } else {
        let rows: Vec<Row> = report
            .checks
            .iter()
            .map(|check| {
                let (label, style) = if check.ok {
                    ("PASS", Style::Ok)
                } else {
                    ("FAIL", Style::Error)
                };
                Row {
                    id: check.name.clone(),
                    cells: vec![
                        Cell::status(label, style),
                        Cell::id(&check.name),
                        Cell::plain(sanitize(&check.detail).into_owned()),
                    ],
                }
            })
            .collect();
        let table = Table {
            headers: vec!["STATUS".into(), "CHECK".into(), "DETAILS".into()],
            rows,
        };
        let view = ListView {
            empty: "No local-domain checks ran.",
            total: None,
        };
        ctx.render_table(&table, &json, &view)?;
    }

    if !report.ok {
        return Err(CliError::Exited(1));
    }
    Ok(())
}
