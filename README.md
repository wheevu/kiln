# Kiln

A reproducible local experiment runner for systems software.

![A Kiln campaign freezes its plan, builds once, executes measured runs, and commits hashed records](docs/campaign-lifecycle.svg)

A TOML specification expands into a deterministic run matrix.
Kiln records the source state, exact process invocation, environment, metrics, logs, artifacts, and hashes needed to inspect the result later.

## Campaign rules

- Freeze the source fingerprint and plan before execution
- Keep mutable status separate from immutable completed records
- Refuse resume when tracked source state has drifted
- Preserve interrupted attempts under their own run IDs
- Require explicit disjoint Linux CPU sets for parallel workers
- Keep target-specific behavior outside Kiln

Kiln makes no throughput or latency claim of its own.
Measurements belong to exported campaign bundles with machine, revision, command, seed, and raw artifacts.

[Install, run, compare, verify, export, and inspect the storage model](GUIDE.md).

- [Architecture](ARCHITECTURE.md)
- [Smallest working experiment](experiments/example.toml)
