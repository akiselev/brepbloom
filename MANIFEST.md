# BrepBloom artifact manifest

The archive is a standalone Rust workspace plus an optional Parasolid integration package.

## Core crates

- `brepbloom-ir` — typed CAD history IR and `BBP/1` serialization.
- `brepbloom-cadfs` — cleaned FeatureScript/CADFS importer.
- `brepbloom-corpus` — corpus grammar, motifs, and parameter statistics.
- `brepbloom-gen` — deterministic generator, mutation, crossover, repair.
- `brepbloom-backend` — process backend protocol and `BBTRACE/1`.
- `brepbloom-diff` — trace comparison.
- `brepbloom-reduce` — ddmin/shrinking/failing-prefix reduction.
- `brepbloom-search` — kernel-guided evolutionary search.
- `brepbloom-dataset` — prefix trajectory JSONL exporter.
- `brepbloom-cli` — command-line frontend.

## Parasolid integration

- `integrations/parasolid-runner` — executable backend using the user's local `parasolid-rs` checkout.
- `scripts/link_parasolid.sh` — links a local checkout into the integration package.
- `scripts/apply_parasolid_extensions.py` — idempotently adds the small safe-wrapper surface BrepBloom needs.
- `inspect_xmt` — reference model inspector built from the same integration package.

## Validation and documentation

- `AGENT_TESTING.md` — required observational end-to-end test protocol.
- `BUILD_STATUS.md` — checks actually performed while building this archive.
- `docs/ARCHITECTURE.md` — architecture/dataflow.
- `docs/FEATURE_COVERAGE.md` — explicit import/execution matrix.
- `docs/VALIDATION_RESULTS_TEMPLATE.md` — reporting template.
- `scripts/validate_core.sh` — formatting/check/clippy/test + CLI smoke gate.
- `scripts/static_sanity.py` — no-Rust-toolchain structural checker.

## Fixtures/examples

- `fixtures/basic.fs` — small FeatureScript import fixture.
- `examples/demo.bbp` — hand-authored BrepBloom program.
