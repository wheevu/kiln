# Kiln

[![CI](https://github.com/stra-ta/kiln/actions/workflows/ci.yml/badge.svg)](https://github.com/stra-ta/kiln/actions/workflows/ci.yml)

Kiln is a reproducible experiment runner for systems software.
You write a TOML spec, Kiln expands it into a deterministic matrix, executes every run natively on your machine, and records content-hashed evidence you can verify and compare later.

It is for benchmarking and A/B experiments where you need to know which exact code produced each number, on which machine, in a single attempt.

## Claim

A Kiln campaign freezes its source fingerprint and expanded plan before executing anything.
Build runs once per campaign.
Each measured run goes through setup, warmup, one measured command, capture, validation, and teardown.

- Deterministic planning. Matrix expansion and seed derivation never depend on filesystem order or timing.
- Immutable records. Final run records and copied artifacts are content-hashed; completed records are never overwritten.
- Crash-safe resume. An interrupted plan resumes with a new run ID and keeps the record from the interrupted attempt. A live process group blocks resume instead of being guessed around.
- Source drift detection. Commit, dirty-tree fingerprint, submodule SHAs, and worktree state are checked before a resume.
- Verifiable storage. Every committed file's hash and size is recorded in a manifest you can re-check with one command.
- Bounded parallel execution. Consecutive plan entries can run concurrently with explicit, disjoint Linux CPU sets while plan and reporting order remain stable.
- Exact process invocation. `run.argv` bypasses `/bin/sh -c`; shell commands remain available through `run.command`.

Kiln owns experiment lifecycle and record keeping.
The invoked program owns everything else: queues, protocols, kernels, workloads, domain rules.

## Evidence

The functional CI suite checks deterministic planning, immutable writes, source-drift refusal, timeout escalation, child-process cleanup, exact argv boundaries, bounded overlap, metric validation, statistical routines, and export/import integrity.
It is correctness evidence, not a performance result.

```bash
./scripts/verify
```

No throughput or latency claim is made by this README.
Performance conclusions belong to committed campaign bundles that identify the machine, source revision, command, seed, and raw artifacts.

## Architecture

![Kiln campaign: freeze plan, build once, measured runs, commit hashed records](docs/campaign-lifecycle.svg)

| Crate | Owns |
| --- | --- |
| `kiln-core` | Domain types and pure domain rules |
| `kiln-spec` | TOML loading, validation, matrix expansion, command resolution |
| `kiln-runner` | Local process execution, launch handshake, affinity, timeouts |
| `kiln-capture` | Provenance, metrics, environment, logs, declared files |
| `kiln-store` | Atomic persistence, hashes, manifests, locks, bundles |
| `kiln-engine` | Campaign lifecycle, bounded scheduling, resume behavior |
| `kiln-compare` | Grouping, aggregation, inference, deltas, gates |
| `kiln-cli` | Argument parsing, output formatting, exit codes |

Dependencies point toward `kiln-core`.
Kiln stays ignorant of target-domain semantics.
Crate boundaries and invariants are documented in [AGENTS.md](AGENTS.md).

## Build

Requires Rust. macOS or Linux.

```bash
cargo build --workspace --locked
cargo install --path . --locked
```

## Verification

Initialize a project and execute the bundled smoke campaign:

```bash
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

Use `argv` when argument boundaries are part of the contract:

```toml
[run]
argv = ["printf", "%s\\n", "{x}"]

[matrix]
x = ["literal shell text: $HOME"]
```

Parallel campaigns require one disjoint CPU set per worker:

```toml
[execution]
parallelism = 2
cpu_sets = [[0], [1]]
order = "alternating"
exclusive_machine = true
```

`order` accepts `plan`, `alternating`, or `seeded-random`.
The random order derives from the experiment seed.
`machine_mode = "cold"` currently enforces an exclusive, sequential, zero-warmup protocol but does not flush OS or device caches.

Cross-repository campaigns declare every participating checkout.
Kiln captures each exact commit plus dirty-tree, submodule, and worktree fingerprints into the immutable plan, then refuses execution or replication if any participant drifted:

```toml
[dependencies]
target = "../weir"
faults = "../loki"
search = "../fenrir"
telemetry = "../ygg"
```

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
| `kiln replicate <ID>` | Run a fresh plan from a verified campaign spec |
| `kiln export <ID> <DEST>` | Copy a verified campaign to a directory bundle |
| `kiln import <BUNDLE>` | Import a verified bundle without rewriting evidence |

## How storage is organized

Campaign state lives under `.kiln/experiments/<id>/`.
Mutable lifecycle status uses `status.json`; final `run.json` records and artifacts are immutable and hashed.
The manifest records the expected hash and size of every committed file, so tampering or partial writes fail `kiln verify`.

Resuming an interrupted plan creates a new run ID and preserves the interrupted attempt's evidence, so a crash never produces a record that mixes two executions.

Functional CI and performance evidence are deliberately separate.
CI verifies behavior on ordinary hosted runners.
A serious measurement campaign should use `exclusive_machine = true`, capture environment and Git state, and retain the exported bundle.

For the complete local confidence suite:

```bash
./scripts/confidence
```

## Documentation

- [ARCHITECTURE.md](ARCHITECTURE.md) - execution model, identity and resume rules, persistence layout
- [AGENTS.md](AGENTS.md) - crate boundaries, invariants, verification commands
- [experiments/example.toml](experiments/example.toml) - smallest working spec

## Status and limitations

Kiln is an experimental pre-1.0 tool.
The next milestone requires a documented `kiln/v1` compatibility policy, replay evidence from at least two independent systems targets, and a complete migration path for any evidence schema change.

- TOML specs only.
- Native execution on macOS and Linux. Shell-mode commands use `/bin/sh -c`; argv-mode commands do not.
- CPU affinity is Linux-only and required by parallel campaign specs.
- Cold-machine mode declares and validates the protocol but does not evict caches.
- Statistical inference is available as a library; the CLI comparison surface still exposes descriptive deltas and gates.
- Stream and declared-artifact quotas fail capture when exceeded. Automatic truncated previews with a separately hashed full stream are not implemented.
- Remote SSH, perf, flamegraph, and power capture are not implemented.
- No daemon, no database, no container orchestration, no DAGs.

## License

Dual licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE) at your option.
