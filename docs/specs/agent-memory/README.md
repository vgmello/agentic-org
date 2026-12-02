# agent-memory tech specs

Technical specifications for the agent-memory subsystem (Agentic Memory OS), imported from the `agent-memory/specs/tech` folder in Google Drive.

Start with the master specification, then read the numbered parts in order.

| Document | Covers |
| --- | --- |
| [Master architectural specification](agent-memory-master-architectural-specification.md) | End-to-end architecture and implementation overview |
| [00 – SQL schema, RRF and prompts](agent-memory-00-sql-schema-rrf-and-prompts.md) | Reference architecture, mathematical models, schemas and prompts |
| [01 – System architecture and topology](agent-memory-01-system-architecture-and-topology.md) | System overview, multi-layer topology, concurrency model, roadmap |
| [02 – JSON schemas and query closers](agent-memory-02-json-schemas-and-query-closers.md) | JSON schemas, runtime envelopes, query-side benchmark closers |
| [03 – Rust implementation and tests](agent-memory-03-complete-rust-implementation-and-tests.md) | Reference Rust source and canary tests |
| [04 – CLI, validator and day-0 indexer](agent-memory-04-cli-validator-and-day0-indexer.md) | Retain validator, entity dedup, async librarian, day-0 indexer, CLI contract |
| [05 – Storage extensions and daemon IPC](agent-memory-05-storage-extensions-and-daemon-ipc.md) | Episodic queue, working memory, cold blobs, write pipeline, daemon/CLI IPC |
| [06 – Benchmark evaluation harness](agent-memory-06-benchmark-evaluation-harness.md) | Benchmark harness, metrics and virtual-time replay engine |

The Google Docs remain the editing source; these files are Markdown exports of them.
