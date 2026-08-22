# Kiln

Kiln is a reproducible experiment runner for systems software.
You write a TOML spec, Kiln expands it into a deterministic matrix, executes every run natively on your machine, and records content-hashed evidence you can verify and compare later.

It is for benchmarking and A/B experiments where you need to know which exact code produced each number, on which machine, in a single attempt.

## What it does

A Kiln campaign freezes its source fingerprint and expanded plan before executing anything.
Build runs once per campaign.
Each measured run goes through setup, warmup, one measured command, capture, validation, and teardown.

![Kiln campaign: freeze plan, build once, measured runs, commit hashed records](docs/campaign-lifecycle.svg)

- Deterministic planning. Matrix expansion and seed derivation never depend on filesystem order or timing.
- Immutable records. Final run records and copied artifacts are content-hashed; completed records are never overwritten.
- Crash-safe resume. An interrupted plan resumes with a new run ID and keeps the record from the interrupted attempt. A live process group blocks resume instead of being guessed around.
- Source drift detection. If tracked files change between the original run and a resume, the campaign refuses to continue rather than silently mixing results.
- Verifiable storage. Every committed file's hash and size is recorded in a manifest you can re-check with one command.

Kiln owns experiment lifecycle and record keeping.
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

| Crate | Owns |
| --- | --- |
| `kiln-core` | Domain types and pure domain rules |
| `kiln-spec` | TOML loading, validation, matrix expansion, command resolution |
| `kiln-runner` | Local process execution, launch handshake, timeouts |
| `kiln-capture` | Provenance, metrics, logs, declared-file capture |
| `kiln-store` | Atomic persistence, hashes, manifests, locks |
| `kiln-engine` | Campaign lifecycle and resume behavior |
| `kiln-compare` | Grouping, aggregation, deltas, gates |
| `kiln-cli` | Argument parsing, output formatting, exit codes |

Dependencies point toward `kiln-core`.
Crate boundaries and invariants are documented in [AGENTS.md](AGENTS.md).

## Documentation

- [ARCHITECTURE.md](ARCHITECTURE.md) - execution model, identity and resume rules, persistence layout
- [AGENTS.md](AGENTS.md) - crate boundaries, invariants, verification commands
- [experiments/example.toml](experiments/example.toml) - smallest working spec

## Status and limitations

Kiln is under active development and v0.1 formats are not stable.

- TOML specs only.
- Native execution through `/bin/sh -c` on macOS and Linux.
- One measured run at a time; campaigns execute sequentially.
- No daemon, no database, no container orchestration, no DAGs.

## License

Dual licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your option.
