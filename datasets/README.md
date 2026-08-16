# Dataset layout

BrepBloom does not redistribute CADFS, ABC, or Parasolid data. Point the CLI at datasets you have obtained under their respective terms.

Recommended local layout:

```text
data/
  cadfs/
    featurescript_rp/       # cleaned CADFS programs
  programs/                 # BBP/1 import results
  traces/                   # BBTRACE/1, same relative paths
  xt/                       # optional Parasolid per-step artifacts
  failures/                 # search/reducer queue
  cadfs.bbcorpus            # mined grammar/statistics
  kernelformer.jsonl        # state/action trajectories
```

Keep source IDs in `Program.name`, `Program.source`, or metadata so an ABC/CADFS model can be joined to external reference B-reps later.
