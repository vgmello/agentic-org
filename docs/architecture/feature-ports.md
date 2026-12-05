# Feature ports: tasks and project documents

This implements the two representative slices of architecture plan W11. Task
listing and project documentation depend on the capabilities their features use.
The office still composes a complete engine and owns each transaction.

## Where to make a change

| Use case | Consumer contract | Policy / feature | Production adapter |
| --- | --- | --- | --- |
| Resolve a task reference | `TaskLookup` | `tasks/ops.rs::require_task` | Blanket forwarding to the existing `TasksRead::resolve_task` |
| Validate task-list filters | `TaskLookup` | `tasks/features/list.rs::list_query` | Same task lookup |
| List a page of tasks | `TaskListRead` (lookup, page, batch of rollups) | `tasks/features/list.rs::list_tasks` | Existing Memory and SQLite task page/rollup queries |
| Authorize a document operation | `ProjectDocsAccessRead` (employee, team chain, project resolution) | `project_docs/access.rs::authorize` | Blanket forwarding to existing organization/project lookups |
| Read or decide a document-tree change | `ProjectDocsRead` plus `ProjectDocsAccessRead` | `project_docs/features/` and `org-docs::project_tree::ops` | Existing Memory/SQLite document queries through `TreeViewAdapter` |
| Validate a rebuilt document tree | `ProjectDocsRead` plus explicit `ProjectsRead` | `project_docs/projector.rs` | The same transaction's document, project, employee and source records |

Paths in this table are relative to `crates/org-office/src/`, except for the
`org-docs` library. SQL stays in `crates/org-office-sqlite/src/`.

The contracts are in [task ports](../../crates/org-office/src/tasks/ports.rs) and
[document ports](../../crates/org-office/src/project_docs/ports.rs). Store entry
points bind them in
[task operations](../../crates/org-office/src/store/open/task_ops.rs) and
[document operations](../../crates/org-office/src/store/open/project_doc_ops.rs).
The composite `ReadOp`/`OfficeEngine` boundary supplies the complete office view;
each feature and its operation implementation declare their own requirements.

## Rules for extending a slice

- Add a capability to the consuming feature's port only when the use case needs
  it. Full `TasksRead`, `ProjectsRead` and `OfficeEngine` interfaces remain useful
  for other operations and projectors; they are not default feature dependencies.
- Keep lookup policy in one place. The adapters delegate task/project reference
  resolution and team ancestry to their existing implementations; they do not
  parse references or walk the hierarchy a second time.
- Keep task paging in the engine and request rollups for the returned page in one
  batch. An unbounded scan or a per-task child query is not a replacement adapter.
- Authorize document reads and writes on the **same view** used by the operation.
  Keep the active-caller check first, missing and hidden projects indistinguishable,
  and archived projects read-only. Media upload retains its pre-decode check and
  reauthorizes on the write transaction.
- Propagate storage failures as storage failures. They must not become a recorded
  business refusal or a successful empty result.
- Keep cross-domain integrity checks on the transaction. Document rebuild still
  checks project/employee existence, attribution, IDs, hashes and index contents.

## Evidence and regression checks

The minimal fakes are compile-time dependency checks: task filter tests implement
only `TaskLookup`; task-list tests implement only `TaskListRead`; document access
tests implement only `ProjectDocsAccessRead`; document feature tests add only
`ProjectDocsRead`. Adding a broad family bound breaks these tests at compilation.

Existing engine tests remain authoritative for Memory/SQLite parity, transaction
behavior, replay/rebuild, authorization and bounded task-list queries. Run:

```sh
cargo test --locked -p org-office
cargo test --locked -p org-office-sqlite
cargo test --locked -p org-platform --test vsa_structure --test file_size_ratchet --test platform_conditionals
cargo test --locked -p org-office --test engine_boundary
cargo test --locked -p agentic-org-web --test dependency_closure
```

The complete required checks remain in [DEVELOPMENT.md](../../DEVELOPMENT.md).
This batch changes Rust dependency contracts; HTTP/CLI payloads, persistence,
project membership policy, task filters and folder locations keep their existing
contracts. Other task reads/writes can adopt this convention in a later cohesive
slice; they are not declared fully decoupled by this change.
