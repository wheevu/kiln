# Kiln

Kiln is a reproducible experiment runner for systems software.
You write a TOML spec, Kiln expands it into a deterministic matrix, executes every run natively on your machine, and records content-hashed evidence you can verify and compare later.

It is for benchmarking and A/B style experiments where the question is not just "what was the number" but "can I trust that this number came from this code, on this machine, run exactly once".

## What it does

A Kiln campaign freezes its source fingerprint and expanded plan before executing anything.
Build runs once per campaign.
Each measured run goes through setup, warmup, one measured command, capture, validation, and teardown.

The guarantees that matter:

- Deterministic planning. Matrix expansion and seed derivation never depend on filesystem order or timing.
- Immutable evidence. Final run records and copied artifacts are content-hashed; completed records are never overwritten.
- Honest resume. An interrupted plan resumes with a new run ID and keeps the evidence from the interrupted attempt. A live process group blocks resume instead of being guessed around.
- Source drift detection. If tracked files change between the original run and a resume, the campaign refuses to continue rather than silently mixing results.
- Verifiable storage. Every committed file's hash and size is recorded in a manifest you can re-check with one command.

Kiln owns experiment lifecycle and evidence.
The invoked program owns everything else: queues, protocols, kernels, workloads, domain rules.

## Quickstart

Requires Rust. macOS or Linux.

```bash
cargo install --path .   # or use cargo run -p kiln-cli -- instead of kiln
kiln init
kiln run experiments/example.toml
```

That runs the bundled example and prints something like:

```text
experiment 01M0NA6208VDNX9M13JA05ZYV5: 1/1 runs completed (state: complete)
```

Then inspect and verify what was recorded:

```bash
kiln inspect <EXPERIMENT_ID>
kiln verify <EXPERIMENT_ID>
# experiment ...: manifest OK
```

All output is also available as JSON with `--format json`.

An experiment spec looks like this (`experiments/example.toml`):

```toml
schema = 1
name = "example"

[run]
command = "echo hello from {x}"
warmup = 0
repetitions = 1

[matrix]
x = ["world"]
```

Every `{placeholder}` must resolve before anything executes.
Matrix dimensions expand into the full cross product, filtered with `-s key=value`.

## Commands

| Command | Purpose |
| --- | --- |
| `kiln init` | Create a new Kiln project directory |
| `kiln plan <SPEC>` | Expand and print the plan without running it |
| `kiln run <SPEC>` | Plan and execute an experiment |
| `kiln resume <ID>` | Resume an interrupted campaign |
| `kiln inspect <ID>` | Show an experiment or run |
| `kiln compare <PREV> <CURR>` | Compare two campaigns with gates and deltas |
| `kiln verify <ID>` | Re-check manifest integrity |

## How storage is organized

Campaign state lives under `.kiln/experiments/<id>/`.
Mutable lifecycle status uses `status.json`; final `run.json` records and artifacts are immutable and hashed.
The manifest records the expected hash and size of every committed file, so tampering or partial writes fail `kiln verify`.

Resuming an interrupted plan creates a new run ID and preserves the interrupted attempt's evidence, so a crash never produces a record that mixes two executions.

## Development

```bash
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
```

The workspace splits into focused crates: `kiln-core` (domain types), `kiln-spec` (TOML loading and matrix expansion), `kiln-runner` (process execution and timeouts), `kiln-capture` (provenance, metrics, logs, files), `kiln-store` (atomic persistence), `kiln-engine` (lifecycle and resume), `kiln-compare` (aggregation and gates), and `kiln-cli`.
Crate boundaries and invariants are documented in [AGENTS.md](AGENTS.md) and [ARCHITECTURE.md](ARCHITECTURE.md).

## Status and limitations

Kiln is under active development and v0.1 formats are not stable.

- TOML specs only.
- Native execution through `/bin/sh -c` on macOS and Linux.
- One measured run at a time; campaigns execute sequentially.
- No daemon, no database, no container orchestration, no DAGs.

No license has been chosen yet.
