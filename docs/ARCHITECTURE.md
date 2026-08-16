# BrepBloom architecture

## 1. Goal

BrepBloom's job is to sample an effectively unbounded distribution of nontrivial, valid B-reps without embedding an expert system containing every CAD construction rule. The system therefore separates **proposal** from **geometric authority**.

The proposal layer manipulates a typed construction program. A kernel backend executes that program. The backend's own validity checker, topology, and numerical invariants decide whether a proposal survives.

```text
 CADFS / other histories                  generated histories
          |                                      ^
          v                                      |
   brepbloom-cadfs                        brepbloom-gen
          |                                      ^
          +-------> typed Program IR ------------+
                       |       |
                       |       +----> corpus mining
                       |               motifs/transitions/params
                       v
                 backend process
                 /      |      \
          Parasolid   CADabra   reference CAD
                 \      |      /
                       v
                    BBTRACE
                 /    |     \
              diff  search  dataset
               |      |       |
            reducer   +----> next proposals
                              |
                              v
                         KernelFormer
```

## 2. Program IR

`brepbloom-ir` is the stable boundary. It intentionally describes feature intent rather than Parasolid API calls.

Core classes:

- primitives: block, cylinder, sphere, cone, torus;
- sketches on canonical/custom/face planes;
- profile operations: extrude, revolve, sweep, loft;
- combination: union/subtract/intersect;
- details: fillet, chamfer, hole, shell;
- transforms: translation, rotation, uniform scale, reflection;
- mirror and circular patterns;
- construction planes/points and deletion;
- `OpaqueCadfs` escape hatch.

Selectors are provenance references (`Body(feature)`, `CreatedBy(feature, type)`, edge/face collections or indices, unions) rather than kernel entity IDs. `RawCadfs` preserves a query that the importer cannot yet normalize.

This distinction is essential for mutation and crossover. Kernel handles are ephemeral; construction provenance survives rewriting.

## 3. CADFS import

The importer scans balanced FeatureScript calls/maps rather than splitting lines. It reconstructs sketch scopes from `newSketch` through `skSolve`, recognizes the CADFS feature vocabulary, normalizes common units, and resolves simple `qCreatedBy`/`qUnion` references into IR selectors.

The importer follows one strict rule: **unknown syntax is preserved, never guessed away**. Unsupported sketch entities become `SketchEntity::RawCadfs`; unsupported features become `OpaqueCadfs`; unresolved queries become `Selector::RawCadfs`.

This means corpus ingestion can precede complete compiler coverage. Coverage can be measured by counting opaque records.

## 4. Empirical grammar

`brepbloom-corpus` learns a baseline proposal distribution without ML:

- marginal feature frequencies;
- `P(op[n+1] | op[n])` counts;
- contiguous motifs of length 2–5;
- model feature-count distribution;
- Welford moments for dimensions, angles, radii, pattern counts, etc.

The generator can use these priors immediately. Later, a transformer policy can replace `choose_next` and parameter sampling while preserving the exact same IR/backend contract.

## 5. Generation, mutation, crossover

Generation is deterministic for a seed. It begins with an analytic or sketch/extrude seed and grows a history using corpus-conditioned proposals.

Mutation operators are typed operations over a valid program rather than arbitrary text edits. Dependency-safe deletion and `repair_dependencies` prevent many structurally impossible histories before invoking a kernel.

Crossover takes a donor tail, remaps donor feature IDs into fresh recipient IDs, and rebinds external references to an available recipient body. This is deliberately conservative. Future subtree interfaces should classify outputs (`Profile`, `Body`, `EdgeSet`, `FaceSet`, `Path`) to make grafting more precise.

## 6. Backend protocol

A backend executable receives:

```text
--input model.bbp
--trace result.bbtrace
--export-dir artifacts/     # optional
```

It must write a `BBTRACE/1` file even when a modeling operation fails whenever possible.

Each snapshot contains:

- feature ID/type and status;
- validity result;
- body/region/shell/face/edge/vertex counts;
- volume/measure and boundary area/periphery;
- axis-aligned bounds;
- optional artifact path;
- diagnostic text.

Backends run out of process because a proprietary kernel can crash, hang, or have singleton-session constraints. Corpus/search workers remain recoverable.

## 7. Parasolid lowering

`integrations/parasolid-runner` depends only on the public safe `parasolid` crate from the user's `parasolid-rs` checkout. A tiny compatibility patch adds two missing high-level modeling conveniences without touching raw bindings.

Important lowering choices:

- sketches are retained structurally until consumed by a profile feature;
- closed line/arc/spline chains are assembled into Parasolid wire edges, then covered by a plane surface;
- circles and ellipses use exact analytic Parasolid geometry;
- extrusion/revolution delegate topology creation to Parasolid;
- holes are constructive cutters plus subtraction;
- fillets/chamfers use Parasolid's blend machinery;
- every produced body runs `Body::check()`;
- every feature snapshots `topology_summary`, mass properties, and bounds;
- optional XT output makes generated results inspectable.

A lowering that cannot preserve semantics returns `Unsupported`. It does not emit an approximation and pretend it is correct.

## 8. Search as the validity engine

`brepbloom-search` is the main answer to the combinatorial rule problem.

For every attempt:

1. tournament-select a valid parent;
2. choose a typed mutation;
3. execute the child in a fresh backend process;
4. reject failed/invalid children;
5. score valid children using IR complexity plus actual topology;
6. retain the best population;
7. archive accepted and failing cases when configured.

The current score combines feature-history complexity with faces, edges, vertices, shells, and regions. It is intentionally replaceable. Multiobjective search should eventually use novelty and coverage objectives instead of one scalar.

## 9. Reduction

Failures are dataset assets, not garbage. `brepbloom-reduce` applies:

- chunk-removal ddmin;
- selector/dependency repair;
- numerical shrinking;
- earliest failing prefix.

That supports both kernel stress testing and automatic compiler implementation. A feature-lowering agent can cluster reduced failures, fix one semantic class, and rerun the corpus.

## 10. Differential validation

The ideal corpus-backed compiler workflow is:

```text
CADFS history prefix k
       |                         |
       v                         v
 reference execution       BrepBloom -> Parasolid
       |                         |
       +------ invariants -------+
```

When ABC supplies corresponding native B-reps, final-state Parasolid output can additionally be compared against those models. The current trace comparator covers topology and coarse numerical invariants; geometry sampling and persistent entity correspondence are the next layer.

## 11. Training records

`brepbloom-dataset` emits one record per feature:

```text
state before feature
+ feature-type history
           -> exact next Feature IR action
+ resulting state
```

This supports behavior cloning immediately and can later be augmented with a B-rep graph encoder. Failed actions may optionally be retained as negative/critic data.

An eventual learned system can have separate heads for:

- operation kind;
- provenance selector/query;
- continuous/discrete parameters;
- success/repair probability.

Parasolid remains in the loop as verifier even after the proposal policy becomes learned.

## 12. Scaling architecture

At large scale, run one model per backend process and shard by seed/model ID. Keep these stores separate:

- immutable source programs;
- normalized `BBP/1` programs;
- execution traces;
- kernel artifacts;
- failure/reducer queue;
- corpus statistics;
- training trajectories.

A content hash of canonical `BBP/1` plus backend/version/config should become the cache key. The current implementation records deterministic seeds but leaves the persistent cache as follow-up work.

## 13. Next high-value compiler coverage

In order:

1. full query normalization and face-derived frames;
2. general `PK_BODY_make_swept_body` lowering;
3. loft lowering;
4. drafted extrusion;
5. pierced shelling;
6. variable/chordal/angle chamfers and variable fillets;
7. complete periodic spline construction and exact curve/curve classification for touching/overlapping multi-loop profiles;
8. B-rep graph/geometry snapshot export;
9. ABC native-B-rep reference loader and geometric correspondence;
10. transformer proposal policy.

These are compiler/runtime extensions, not reasons to redesign the generator.
