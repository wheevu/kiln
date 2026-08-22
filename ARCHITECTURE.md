# Kiln architecture

## Boundary

Kiln owns experiment planning, execution, evidence capture, integrity checks, comparison, and reproduction.
The invoked program owns queues, protocols, kernels, workloads, and every other domain rule.

## Initial execution model

A campaign freezes its source fingerprint and expanded plan before executing anything.
Build runs once per campaign.
Each measured plan runs setup, configured warmups, one measured command, capture, validation, and teardown.

Campaigns execute sequentially in v0.1.
Command strings run through `/bin/sh -c` on macOS and Linux.

## Identity and resume

`RunPlanId` identifies a frozen matrix cell and repetition.
`RunId` identifies one actual attempt to execute that plan.
Completed run records never change.
Resuming an interrupted plan creates a new run ID and preserves evidence from the interrupted attempt.

## Persistence

Mutable lifecycle state uses `status.json`.
Final `run.json` records and artifacts are immutable and content-hashed.
The campaign manifest records the expected hash and size of every committed file.

## Crates

The workspace crate boundaries and invariants are documented in `AGENTS.md`.
