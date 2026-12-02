# Entity IDs and idempotency keys

Owner rule, 2026-12-02. It applies to every client (browser, `agent-os`, the operator CLI)
and to every create or mutation call.

## The rule

- **The office generates entity IDs.** Tasks, teams, people, projects, comments, messages
  and every other created entity get their ID from the office that accepts the request. The
  office returns the new ID in the response.
- **The client generates one idempotency key per user action:** its command ID, a UUIDv7.
  The client keeps the same key for every retry of that action.
- **A repeated key returns the original answer** (the stored reply, including the created
  ID). A repeated key with a changed payload is refused with `operation_reused`.
- **A client never chooses an entity ID for creation.** Existing places that do are being
  removed.
- **Internal producers** (office code that creates entities on its own behalf) mint IDs
  directly and need no key.

## Client behaviour

- **Lost reply, timeout or unreadable response:** retry with the same key. The office
  either creates the entity or returns the original answer, so exactly one entity exists.
- **Definite refusal** (validation error, not authorized): the action is over. A corrected
  resubmission is a new action with a new key.
- **The user edits after a lost reply:** keep the key. If the office answers
  `operation_reused`, show that the earlier attempt may already exist and let the user
  discard the draft. Never silently create a second entity.
- **Create flows with follow-up steps** (for example a team create followed by member
  moves) use the ID returned by the create, and run the follow-ups only after the create is
  confirmed.

## Known gaps

- **Retry against a different office.** A receipt lives only in the office that accepted
  the request, so a retry routed elsewhere would create a duplicate. Route retries to the
  same office. This only matters once several offices accept writes (milestone 3).
- **Key age limit.** A key older than about 29 days (the admission window) may be refused
  as `expired`; a retry after that needs a new action with a new key. Receipts are kept 30
  days, and a known key replays its stored answer.

## Status

An audit on 2026-12-02 found 17 of 98 entry points conforming. The parent repo report is
`backlog/docs/reports/doc-121`.

The main work, in order:
1. Return created IDs in every create response. Team, person and project creates currently
   return only a status.
2. Move task, comment, team, person and message creation to office-minted IDs.
3. `agent-os` uses UUIDv7 keys and stops deriving entity IDs from them.
4. Remove wire fields the office ignores.

Messages use the message ID as the retry key today. They move to the same rule, which
supersedes ADR-0003 decision 9.
