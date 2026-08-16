# BrepBloom build status

This file records what was actually verified in the artifact-building environment. It is intentionally separate from `AGENT_TESTING.md`, which is the acceptance protocol for a machine that has Rust, the CADFS corpus, `parasolid-rs`, and a working Parasolid runtime.

## Implemented

- kernel-independent typed `BBP/1` CAD-program IR and round-trip serializer;
- tolerant CADFS / cleaned FeatureScript importer with lossless opaque fallbacks;
- corpus statistics, transition grammar, and 2–5 feature motif mining;
- deterministic corpus-conditioned generation, adversarial parameter excursions, typed mutation, crossover, and dependency repair;
- process-isolated backend protocol and `BBTRACE/1` execution traces;
- topology/numeric trace diffing;
- ddmin feature reduction, parameter shrinking, and earliest-failing-prefix search;
- backend-guided evolutionary search with actual-geometry novelty gating;
- KernelFormer-style prefix trajectory JSONL export;
- CLI for import, mining, generation, mutation, crossover, execution, reduction, search, dataset export, and parallel batch execution;
- Parasolid runner against `parasolid-rs`, including primitives, planar sketches, common nested profile loops, extrusion, revolution, booleans, fillet, chamfer, holes, closed shelling, transforms, mirror, and circular patterns;
- reference Parasolid/XMT inspector emitting the same trace format;
- idempotent `parasolid-rs` high-level compatibility patch for planar wire covering and chamfer;
- mandatory observational validation protocol in `AGENT_TESTING.md`.

## Checks performed while building this archive

The following checks were actually run successfully:

```text
python3 -m py_compile scripts/*.py
python3 scripts/static_sanity.py
```

`static_sanity.py` parses every Cargo manifest, validates local path dependencies (except the intentionally unlinked Parasolid vendor checkout), scans all Rust source for unbalanced delimiters while respecting comments/string forms, and rejects merge-conflict markers.

The Parasolid extension patcher was also exercised twice against a disposable mock checkout to verify idempotence: the first invocation inserted each extension once, and the second made no changes.

## Rust compilation status in the artifact environment

`cargo`, `rustc`, `rustfmt`, and `rust-analyzer` were not preinstalled. A Rust 1.85 toolchain installation was attempted through rustup/standalone distribution and Debian package paths. Outbound transport from the shell workspace is blocked, so the toolchain payload could not be downloaded. No Rust compilation is therefore claimed for this archive in this environment.

This is a hard acceptance item, not a waived one. On the target machine, start with:

```bash
./scripts/validate_core.sh
```

Then perform the Parasolid and observational phases in `AGENT_TESTING.md`. Do not mark the project validated for dataset production until those phases are complete and their observed results are recorded in `VALIDATION_RESULTS.md`.

## Known intentional execution gaps

These are represented explicitly as `unsupported`; the runner must not silently approximate them:

- general path sweep (`PK_BODY_make_swept_body` wrapper still needed);
- loft (`PK_BODY_make_lofted_body` wrapper still needed);
- drafted extrusion;
- angle-form chamfer;
- pierced-face shelling;
- periodic closed splines that do not repeat their endpoint;
- unresolved/advanced FeatureScript queries and face-derived sketch planes;
- touching/overlapping profile loops whose region topology cannot be safely inferred from the current importer representation.

Opaque/unsupported features can still be mined from histories; they are excluded from trusted geometry labels until a lowering is implemented and validated.
