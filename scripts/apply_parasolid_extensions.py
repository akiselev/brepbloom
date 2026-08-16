#!/usr/bin/env python3
"""Idempotently add the tiny BrepBloom-facing wrappers missing from parasolid-rs.

The script deliberately patches the high-level `parasolid` crate, not
`parasolid-sys`, so the BrepBloom runner never calls raw PK_* symbols itself.
It refuses to guess if the expected impl blocks cannot be found.
"""
from __future__ import annotations
import argparse
from pathlib import Path

EDGE_METHOD = r'''

    /// Cover one connected, closed planar wire loop with a planar sheet face.
    ///
    /// This is the construction primitive BrepBloom needs to turn arbitrary
    /// line/arc/NURBS sketch loops into an extrusion/revolution profile. The
    /// input edges may come from different temporary wire bodies; Parasolid
    /// first joins them into one wire body, then creates one face from the
    /// connected loop and attaches the supplied plane surface.
    pub fn make_planar_sheet(edges: &[Edge], plane: crate::geom::Axis2) -> PsResult<Body> {
        if edges.is_empty() {
            return Err(crate::error::PsError::Session(
                "make_planar_sheet requires at least one edge".into(),
            ));
        }

        let body = Edge::make_wire_body(edges)?;
        let body_edges = body.edges()?;
        let representative = body_edges.first().ok_or_else(|| {
            crate::error::PsError::Session("wire body contained no edges".into())
        })?;

        // PK_EDGE_make_faces_from_wire takes one representative edge per
        // connected loop, not every edge in the loop. With one loop we create
        // exactly one face. The created face initially has no surface.
        let reps = [representative.tag];
        let senses = [PK_LOGICAL_true];
        let shared_loop = [-1i32];
        let mut new_faces = [PK_ENTITY_null; 1];
        pk_call!(PK_EDGE_make_faces_from_wire(
            1,
            reps.as_ptr(),
            senses.as_ptr(),
            shared_loop.as_ptr(),
            new_faces.as_mut_ptr(),
        ));

        let surf = crate::Surf::plane(plane)?;
        let surfs = [surf.tag()];
        let face_senses = [PK_LOGICAL_true];
        pk_call!(PK_FACE_attach_surfs(
            1,
            new_faces.as_ptr(),
            surfs.as_ptr(),
            face_senses.as_ptr(),
        ));
        Ok(body)
    }
'''

BODY_METHOD = r'''

    /// Chamfer the selected edges with constant face offsets, modifying this
    /// body in place. `width_2` defaults to `width_1` for an equal-offset
    /// chamfer. The implementation mirrors `fillet_edges`: attach blend
    /// attributes, then realize them with `PK_BODY_fix_blends`.
    pub fn chamfer_edges(
        &self,
        edges: &[Edge],
        width_1: f64,
        width_2: Option<f64>,
    ) -> PsResult<i32> {
        if edges.is_empty() {
            return Ok(0);
        }
        let edge_tags: Vec<PK_EDGE_t> = edges.iter().map(|e| e.tag()).collect();
        let mut n_set: c_int = 0;
        let mut set_edges: *mut PK_EDGE_t = std::ptr::null_mut();
        pk_call!(PK_EDGE_set_blend_chamfer(
            edge_tags.len() as c_int,
            edge_tags.as_ptr(),
            width_2.unwrap_or(width_1),
            width_1,
            std::ptr::null(),
            std::ptr::null(),
            &mut n_set,
            &mut set_edges,
        ));
        unsafe {
            let _ = PkArray::from_raw(set_edges, n_set);
        }

        let mut n_blends: c_int = 0;
        let mut blends: *mut PK_FACE_t = std::ptr::null_mut();
        let mut unders: *mut PK_FACE_array_t = std::ptr::null_mut();
        let mut topols: *mut c_int = std::ptr::null_mut();
        let mut fault: PK_blend_fault_t = 0;
        let mut fault_edge: PK_EDGE_t = PK_ENTITY_null;
        pk_call!(PK_BODY_fix_blends(
            self.tag,
            std::ptr::null(),
            &mut n_blends,
            &mut blends,
            &mut unders,
            &mut topols,
            &mut fault,
            &mut fault_edge,
        ));
        unsafe {
            let _ = PkArray::from_raw(blends, n_blends);
            let _ = PkArray::from_raw(topols, n_blends);
        }
        Ok(n_blends)
    }
'''


def insert_before_impl_close(path: Path, marker: str, method: str) -> bool:
    text = path.read_text()
    method_name = method.split("pub fn ", 1)[1].split("(", 1)[0]
    if f"pub fn {method_name}(" in text:
        return False
    pos = text.rfind("\n}")
    if pos < 0 or marker not in text:
        raise SystemExit(f"cannot safely patch {path}; expected marker {marker!r}")
    path.write_text(text[:pos] + method + text[pos:])
    return True


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("parasolid_rs", type=Path)
    args = ap.parse_args()
    root = args.parasolid_rs.resolve()
    edge = root / "crates/parasolid/src/edge.rs"
    body = root / "crates/parasolid/src/body.rs"
    changed = []
    if insert_before_impl_close(edge, "pub fn make_wire_body", EDGE_METHOD):
        changed.append(str(edge))
    if insert_before_impl_close(body, "pub fn fillet_edges", BODY_METHOD):
        changed.append(str(body))
    if changed:
        print("patched:")
        for p in changed:
            print(f"  {p}")
    else:
        print("parasolid-rs already contains all BrepBloom extension methods")


if __name__ == "__main__":
    main()
