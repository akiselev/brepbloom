# Agent validation protocol for BrepBloom

This is not a “run `cargo test` and report green” checklist. The purpose of BrepBloom is to create valid, diverse geometry. A validating agent must compile the code, execute real kernel workloads, inspect the outputs, investigate surprising results, and leave a written record of what it actually observed.

Create `VALIDATION_RESULTS.md` from `docs/VALIDATION_RESULTS_TEMPLATE.md` before starting. Record commands, environment, commit hashes, counts, failures, representative seeds, and visual observations as you go.

## Acceptance rule

Do **not** declare BrepBloom validated unless all of the following are true:

1. the core workspace compiles, formats, lints, and tests;
2. the Parasolid runner compiles against the exact local `parasolid-rs` checkout and real `pskernel.dll` runtime;
3. simple semantic goldens produce the expected topology/volume/bounds;
4. imported real CADFS samples execute at a measured success/unsupported/failure rate;
5. generated and mutated programs are executed through Parasolid, not the mock backend;
6. a stratified sample of exported geometry is opened and visually inspected;
7. at least several actual failures are reduced and the reduced programs are re-executed to prove the predicate remains true;
8. deterministic seeds reproduce identical `BBP/1` output and materially identical traces;
9. the validation report includes anomalies and limitations, not only successes.

If any requirement cannot be performed, state that requirement as **not validated**.

---

## Phase 0 — pin the environment

Record:

```bash
rustc -Vv
cargo -V
git -C /path/to/brepbloom rev-parse HEAD
git -C /path/to/parasolid-rs rev-parse HEAD
```

Record the Parasolid kernel version printed into the first real `BBTRACE/1` file and the OS/Wine/native runtime arrangement.

Use Rust 1.85+.

## Phase 1 — core compiler hygiene

From the BrepBloom root:

```bash
./scripts/validate_core.sh
```

That script should run formatting, `cargo check` for all targets, Clippy, tests, doc tests, and deterministic CLI smoke tests. Read the output. Do not merely record its exit status.

Then inspect the API/documentation manually:

- make sure `cargo run -p brepbloom -- help` documents every implemented command;
- inspect `examples/demo.bbp` with the CLI;
- import `fixtures/basic.fs` and compare its feature sequence to the source;
- deliberately corrupt a selector/reference and confirm `brepbloom validate` rejects it;
- deliberately feed malformed FeatureScript and confirm the importer preserves unsupported material rather than panicking or silently deleting it.

Record what happened.

## Phase 2 — connect and test `parasolid-rs`

Assuming sibling checkouts:

```bash
./scripts/link_parasolid.sh ../parasolid-rs
python3 scripts/apply_parasolid_extensions.py ../parasolid-rs
python3 scripts/apply_parasolid_extensions.py ../parasolid-rs   # idempotence: no second change

git -C ../parasolid-rs diff --check
cargo fmt --manifest-path ../parasolid-rs/Cargo.toml
cargo fmt --manifest-path ../parasolid-rs/Cargo.toml -- --check
cargo test --manifest-path ../parasolid-rs/Cargo.toml
cargo build --manifest-path integrations/parasolid-runner/Cargo.toml --release
```

Inspect the `parasolid-rs` diff. The compatibility script should add only the high-level planar-wire-cover and chamfer conveniences. Make sure it has not touched generated bindings or unrelated code.

Run the existing `parasolid-rs` test harness against the real DLL before blaming BrepBloom for any kernel/session issue.

## Phase 3 — semantic golden models

Create a dedicated output directory. Run each case through the real runner with `--export-dir`.

At minimum validate:

### A. Block

A `20 × 10 × 4` block should have:

- one solid body;
- 6 faces, 12 edges, 8 vertices;
- volume 800 in the selected unit system;
- bounds matching the Parasolid block convention used by `parasolid-rs`.

Do not hard-code a guessed origin convention into BrepBloom tests until the actual `parasolid-rs` primitive test confirms it.

### B. Rectangle sketch → extrude

Import `fixtures/basic.fs`, execute it, and compare its final volume against rectangle area × depth. Confirm the sketch itself does not create a bogus solid snapshot.

### C. Circle → extrude

Create a circle profile with known radius/depth and compare volume to `π r² h`.

Also create a rectangle-with-inner-circle profile. Confirm the inner loop becomes a through-hole rather than a second independent solid. Add a nested island (outer loop → hole → island) and confirm the island is emitted as a separate material component. A touching/overlapping-loop sketch must report `unsupported` rather than guessing region topology.

### D. Revolve

Create a rectangular profile offset from the revolution axis. Verify the resulting topology, bounds, and volume against an analytical torus/ring-volume calculation where applicable.

### E. Boolean subtraction

Subtract a cylinder passing through a block. Check the expected volume decrement and inspect the cut faces.

### F. Fillet and chamfer

Run them on one/few selected edges, not only `AllEdges`. Verify face/edge counts change and visually confirm the correct edges were modified. Measure that a too-large radius produces a controlled backend failure rather than invalid output.

### G. Hole variants

Inspect simple, counterbore, and countersink outputs. Confirm direction/origin semantics: a valid-looking hole on the wrong side of the body is a failed test.

### H. Shell

Hollow a simple block. Check the material volume against outer-minus-inner expectation and inspect the internal void. Current pierced-face shelling must report `unsupported`, not silently create a closed hollow.

### I. Transform/mirror/pattern

Check body count, bounds, and actual placement. A pattern with `count = N` must visibly have N instances at the requested angular spacing.

For every golden, open at least the final XT artifact in a viewer capable of reading the output. If your usual viewer cannot read the emitted extension, convert through a trusted CAD tool and record the conversion path. Screenshot paths or descriptive observations belong in `VALIDATION_RESULTS.md`.

## Phase 4 — real CADFS import coverage

Use the actual cleaned CADFS `featurescript_rp` corpus, not only fixtures.

Start with reproducible subsets, for example the lexicographically first 100, then 1,000, then a random 10,000 with a recorded seed/list.

```bash
cargo run -p brepbloom --release -- batch-import \
  /data/CADFS/featurescript_rp \
  --out /data/brepbloom/programs

cargo run -p brepbloom --release -- mine \
  /data/brepbloom/programs \
  --out /data/brepbloom/cadfs.bbcorpus
```

Measure and record:

- files attempted/imported;
- parser diagnostics;
- number and fraction of `OpaqueCadfs` features;
- number and fraction of `RawCadfs` selectors/sketch entities;
- feature frequency distribution;
- top motifs;
- length distribution;
- suspicious parameter distributions/outliers.

Open at least 20 imported `BBP/1` files across low/median/high feature counts and compare the normalized history to the FeatureScript source. Look specifically for incorrect feature order, wrong source feature IDs, unit mistakes, empty selectors, and dropped sketch entities.

Do not advance to large-scale execution if the importer is obviously mistranslating common operations.

## Phase 5 — Parasolid execution coverage on CADFS

Execute a stratified real subset. Do not treat unsupported lowerings as kernel failures.

Capture for every model:

- success;
- explicit unsupported feature and first unsupported step;
- modeling failure and first failed step;
- invalid B-rep after a nominally successful call;
- process crash/nonzero exit/protocol failure.

Aggregate by feature kind and first-failure reason.

For successful examples, retain per-step XT for a smaller stratified sample:

- 5 short histories;
- 5 near median length;
- 5 long histories;
- 5 with many booleans/blends/patterns;
- 5 randomly sampled successes.

Open **all 25** final models. For at least 10, scrub through several intermediate step artifacts as well. Confirm that feature progression resembles the imported construction history.

If a model is topologically valid but visually nonsensical relative to the FeatureScript, count it as a semantic lowering failure.

## Phase 6 — differential tests against source/reference geometry

Where a CADFS model can be joined to an ABC reference model or another trusted execution of the same FeatureScript, compare:

1. body count;
2. topology counts;
3. AABB;
4. volume/area;
5. sampled geometry if the reference tooling supports it;
6. visual overlay for representative mismatches.

Use `brepbloom diff` for trace-level comparisons, but do not assume equal topology counts prove equal geometry.

For mismatches, find the earliest failing prefix. Classify each as importer error, selector/provenance error, lowering semantic error, unsupported feature, or reference/version discrepancy.

## Phase 7 — generator distributions

Generate at least 1,000 programs from the mined CADFS corpus over a recorded seed range.

Check:

- deterministic reproduction of selected seeds;
- feature-count and operation distributions versus the source corpus;
- parameter ranges and obvious unit explosions;
- selector validity (`brepbloom validate` must pass every generated program);
- diversity: hashes should not collapse to a small number of repeated histories.

Execute them through Parasolid. Record acceptance by generator feature and by failure reason.

Inspect at least 30 successful outputs stratified by actual topology complexity, not only feature count. Include the smallest, median, largest face-count examples, high-genus/multi-body cases if present, and several random samples.

Ask concrete questions while looking at each model:

- Is it nonempty?
- Is its scale plausible?
- Did features affect the intended body?
- Are pattern copies where expected?
- Are holes/booleans actually intersecting their targets?
- Are there absurd detached tool bodies caused by a semantic mistake?
- Does reported body/face count roughly agree with what is visible?

Record examples that fail these observations even if `Body::check()` says valid.

## Phase 8 — evolutionary search

Run several searches with different starting models and seeds. Example:

```bash
cargo run -p brepbloom --release -- search seed.bbp \
  --backend integrations/parasolid-runner/target/release/brepbloom-parasolid-runner \
  --attempts 5000 --population 48 --target 800 \
  --archive validation/search-001 \
  --out validation/search-001-best.bbp \
  --best-trace validation/search-001-best.bbtrace
```

Plot or tabulate best score versus accepted candidate index. Confirm that actual face/edge counts generally increase instead of the optimizer gaming only IR feature count.

Inspect the best model from every run plus several intermediate accepted candidates. Search is successful only if growing scores correspond to genuinely more complex valid geometry.

Watch for pathological objectives:

- huge disconnected pattern clouds;
- repeated no-op transforms;
- microscopic features that add history but no useful geometry;
- scale explosions;
- duplicated bodies counted as “complexity.”

If seen, adjust scoring/novelty criteria and rerun rather than declaring the search successful.

## Phase 9 — adversarial generation

Increase `adversarial_probability` in a small test harness or add a CLI knob if needed. Exercise:

- near-zero dimensions above model tolerance;
- very large/small ratios;
- fillets close to local feature size;
- nearly tangent boolean tools;
- nearly coincident geometry;
- repeated booleans;
- deep feature histories;
- high pattern counts.

The desired result is not “everything succeeds.” The desired result is controlled classification: valid success, clean Parasolid modeling failure, explicit unsupported, or isolated process failure with a reducer input.

## Phase 10 — reducer proof

Pick at least 10 distinct real failures from CADFS/search, preferably from different feature classes.

Run `brepbloom reduce`. For each:

1. execute the original and capture the failure;
2. reduce it;
3. execute the reduced program independently;
4. verify the same failure predicate still occurs;
5. manually inspect the reduced history;
6. record reduction ratio and whether it exposed the underlying issue.

A reducer that merely emits a smaller program without re-proving the predicate is not validated.

## Phase 11 — KernelFormer trajectory export

Build a trajectory dataset from real successful traces:

```bash
cargo run -p brepbloom --release -- dataset \
  /data/brepbloom/programs \
  /data/brepbloom/traces \
  --out /data/brepbloom/kernelformer.jsonl
```

Then programmatically parse every JSON line using a standard JSON parser. Verify:

- record count equals the sum of included feature prefixes;
- history length equals step index;
- action feature ID matches source `BBP/1`;
- state corresponds to the previous trace snapshot;
- outcome corresponds to the current snapshot;
- numeric values are finite or null;
- no accidental kernel handles or machine-local pointers are present.

Randomly inspect at least 50 records against source program/trace pairs.

## Phase 12 — long-run/process robustness

Run enough backend processes to expose resource leaks and singleton/session cleanup bugs. A useful initial soak is 10,000 short model executions.

Observe:

- resident memory trend of the parent worker;
- orphaned backend processes;
- temp-directory cleanup;
- file descriptor growth;
- deterministic behavior under repeated identical seeds;
- whether one kernel crash affects subsequent executions.

If parallelizing, use multiple backend **processes** rather than assuming a Parasolid session is thread-safe.

## Phase 13 — final report

`VALIDATION_RESULTS.md` must include:

- exact commits/tool versions;
- what was actually run;
- source corpus subset IDs;
- import coverage numbers;
- execution success/unsupported/failure/crash rates;
- complexity-search results;
- reducer results;
- visual inspection table with artifact paths and observations;
- unresolved semantic mismatches;
- reproducible failure seeds/programs;
- recommended next engineering work.

Finish with one of:

- **VALIDATED FOR DATASET PRODUCTION** — only after real corpus + kernel + visual/differential checks;
- **VALIDATED FOR EXPERIMENTAL GENERATION ONLY** — core works but semantic coverage is incomplete;
- **NOT VALIDATED** — any fundamental correctness issue remains.

Do not use “tests pass” as the conclusion. The conclusion must be supported by observed generated geometry.
