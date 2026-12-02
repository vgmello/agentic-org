# `agent-os`

Thin composition root for the Agentic Org agent CLI (`org-agent-cli` + `org-command` + `org-client`).

- Every command uses the shared `org-command` grammar (`agent-os <resource> <verb> [--flag <value>]...`) and returns one structured envelope (`ok`, `data`, `meta`, `error`).
- `--help`, `--schema`, and `--version` run without a session binding.
- Managed runs require an office-injected session binding (`AGENT_OS_BINDING_FILE` / `AGENT_OS_SESSION_TOKEN`); external BYOA sessions (`ADR-0036`) authenticate via human-approved Ed25519 + RAM-token workspace leases (`agent-os login --as @<handle>` / `whoami` / `logout` / `context` / `exec`). There is no file-spool or relay fallback.

## Build & Test

```sh
scripts/affected-tests.sh --category unit   # or: cargo test -p org-agent-cli -p agent-os
```
