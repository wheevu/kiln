# Kiln engineering guide

## Purpose

Kiln is a reproducible local experiment runner for systems software.
It plans commands, executes them, records evidence, verifies artifacts, and compares campaigns.
Project binaries keep ownership of domain behavior.

## Current boundaries

- TOML specifications only.
- Native macOS and Linux execution through exact argv or explicit `/bin/sh -c` mode.
- Bounded parallel execution requires explicit, disjoint Linux CPU sets.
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
- Parallel workers may finish out of order, but the immutable plan and accounting order remain stable.
- Seed replay reproduces planned inputs. It does not promise equivalent performance observations.
- Mutable status files remain separate from immutable final records.
- Final records and copied artifacts are content-hashed.
- A resume never overwrites a completed run record.
- Replication creates a new campaign and never mutates the source campaign.
- Declared dependency names, paths, commits, and dirty-tree fingerprints are immutable plan inputs.
- Percentiles are never arithmetically averaged across runs.
- Kiln never modifies Git state to reproduce a run.
- Diagnostics use stderr and machine-readable results use stdout.

## Verification

Run these from the repository root:

Use `./scripts/verify` for the functional suite.
Use `./scripts/confidence` for formatting, Clippy, all-feature tests, and release builds.

Start with the narrowest affected crate before running the workspace checks.

## Lab-wide contracts

- See https://github.com/stra-ta/.github/blob/main/LAB_RULES.md and https://github.com/stra-ta/.github/blob/main/EVIDENCE.md and https://github.com/stra-ta/.github/blob/main/COMPATIBILITY.md for lab-wide naming, evidence, and schema contracts.
- Per https://github.com/stra-ta/.github/blob/main/CONTRIBUTING.md, contributions require the target repo's AGENTS.md, README, and relevant design note, preserve repo boundaries, add the narrowest regression test, run one-command verification, and keep performance claims tied to committed manifests.
