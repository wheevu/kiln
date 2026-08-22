# Kiln engineering guide

## Purpose

Kiln is a reproducible local experiment runner for systems software.
It plans commands, executes them, records evidence, verifies artifacts, and compares campaigns.
Project binaries keep ownership of domain behavior.

## v0.1 boundaries

- TOML specifications only.
- Native macOS and Linux execution through `/bin/sh -c`.
- One measured run at a time.
- No daemon, database, network runner, container orchestration, or general DAG.
- No project-specific behavior in Kiln crates.

## Crate boundaries

- `kiln-core`: serializable domain records and pure domain rules.
- `kiln-spec`: TOML loading, validation, normalization, matrix expansion, and command resolution.
- `kiln-runner`: local process execution and timeout handling.
- `kiln-capture`: provenance, metric, log, and declared-file capture.
- `kiln-store`: atomic persistence, immutable records, hashes, manifests, and locks.
- `kiln-engine`: lifecycle orchestration and resume behavior.
- `kiln-compare`: grouping, aggregation, deltas, and gates.
- `kiln-cli`: argument parsing, output formatting, and exit codes.

Dependencies point toward `kiln-core`.
`kiln-core` must not execute subprocesses or persist campaigns.
Keep runner behavior independent of experiment semantics.

## Invariants

- Planning resolves every placeholder before execution.
- Matrix expansion and seed derivation are deterministic.
- Mutable status files remain separate from immutable final records.
- Final records and copied artifacts are content-hashed.
- A resume never overwrites a completed run record.
- Kiln never modifies Git state to reproduce a run.
- Diagnostics use stderr and machine-readable results use stdout.

## Verification

Run these from the repository root:

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

Start with the narrowest affected crate before running the workspace checks.
