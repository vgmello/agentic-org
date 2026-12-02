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
- **`operation_reused` (the key was already used with a different payload):** treat it like an
  edit conflict. Refetch the entity's current state, show the user what changed, and let them
  reapply their edit as a new action with a new key against the latest version. Never
  silently create a second entity.
- **Create flows with follow-up steps** (for example a team create followed by member
  moves) use the ID returned by the create, and run the follow-ups only after the create is
  confirmed.

## Why one key per action is enough

Each client is bound to one office: the browser through its gateway, `agent-os` through its
office binding, and the operator CLI through its selected instance and office. A retry therefore always returns to the office that holds the receipt.

## Status

An audit on 2026-12-02 found 17 of 98 entry points conforming. The parent repo report is
`backlog/docs/reports/doc-121`.

The main work, in order:
1. Every create response returns the created ID (owner decision). Team, person and project
   creates currently return only a status.
2. Move task, comment, team, person and message creation to office-minted IDs.
3. `agent-os` uses UUIDv7 keys and stops deriving entity IDs from them.
4. Remove wire fields the office ignores.

Messages use the message ID as the retry key today. They move to the same rule, which
supersedes ADR-0003 decision 9.
