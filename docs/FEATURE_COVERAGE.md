# Feature coverage

This matrix distinguishes **IR/import support** from **Parasolid execution support**. An importer can preserve a feature before the backend knows how to lower it.

| Feature | IR | CADFS import | Parasolid runner | Notes |
|---|---:|---:|---:|---|
| block/cylinder/sphere/cone/torus | yes | n/a | yes | Exact Parasolid primitives |
| sketch lines | yes | yes | yes | Closed planar chains |
| sketch circles | yes | yes | yes | Exact analytic |
| sketch arcs | yes | yes | yes | Parametric circle intervals |
| sketch ellipses | yes | preserved/import path | yes | Exact analytic curve + planar cover |
| sketch splines | yes | preserved/import path | partial | Non-periodic B-curves; periodic closure still explicit unsupported |
| multiple nested sketch loops | yes | yes | yes/common case | Containment nesting: even-depth material, immediate odd-depth holes; touching/overlapping loops are explicit unsupported |
| arbitrary raw sketch entity | lossless | yes | no | `RawCadfs` |
| extrude | yes | yes | yes | Draft angle currently unsupported |
| revolve | yes | yes | yes | Profile spin |
| general sweep | yes | yes | no | Needs `PK_BODY_make_swept_body` wrapper |
| loft | yes | yes | no | Needs `PK_BODY_make_lofted_body` wrapper |
| union/subtract/intersect | yes | yes | yes | Parasolid regularized booleans |
| fillet | yes | yes | yes | Constant radius |
| chamfer | yes | yes | yes | Constant 1/2-offset; angle form unsupported |
| hole | yes | yes | yes | Cylinder + optional counterbore/countersink cutters |
| shell | yes | yes | partial | Closed hollow yes; pierced-face shell explicit unsupported |
| transform | yes | yes | yes | Translate/rotate/uniform-scale/reflect |
| mirror | yes | yes | yes | Body-copy reflection |
| circular pattern | yes | yes | yes | Body-copy rotation pattern |
| construction plane/point | yes | yes | stored | No model topology produced |
| delete bodies | yes | yes | stored | History semantics represented |
| unresolved FeatureScript query | lossless | yes | no | `Selector::RawCadfs` |
| unknown/future CADFS feature | lossless | yes | no | `OpaqueCadfs` |

## Why unsupported is a first-class result

A dataset generator must not quietly replace a loft with a transform or a face-derived query with “first face.” Such substitutions create plausible-looking but mislabeled training pairs. `BBTRACE/1` therefore distinguishes `success`, `failed`, `unsupported`, and `skipped`.

Corpus mining can still use histories with opaque records. Kernel execution/search should restrict itself to the executable subset until the corresponding lowering is validated against reference models.

## Existing Parasolid reference models

`integrations/parasolid-runner` also builds `inspect_xmt`, which receives an existing text Parasolid transmit model using the same `parasolid-rs` frustrum and emits a one-snapshot `BBTRACE/1`. Copy/rename external reference files to the extension expected by the current `parasolid-rs` frustrum (`.xmt_txt`) when necessary, then compare the resulting trace against a BrepBloom final trace with `brepbloom diff --final-only`.
