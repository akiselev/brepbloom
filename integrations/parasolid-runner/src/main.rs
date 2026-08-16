use brepbloom_backend::{Snapshot, StepStatus, Trace};
use brepbloom_ir::{
    BooleanKind, Feature, FeatureId, Frame, NewBodyOp, PlaneRef, Primitive, Program,
    Selector, SketchEntity, TransformKind, Vec2 as IrVec2, Vec3 as IrVec3,
};
use parasolid::{Axis2, Body, Curve, Edge, FrustrumConfig, Session, SessionConfig, Transform, Vec3};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
struct SketchDef {
    frame: Frame,
    entities: Vec<SketchEntity>,
}

struct Executor {
    bodies: BTreeMap<FeatureId, Vec<Body>>,
    sketches: BTreeMap<FeatureId, SketchDef>,
    export_dir: Option<PathBuf>,
}

impl Executor {
    fn new(export_dir: Option<PathBuf>) -> Self {
        Self { bodies: BTreeMap::new(), sketches: BTreeMap::new(), export_dir }
    }

    fn execute(&mut self, id: FeatureId, feature: &Feature) -> Result<Vec<Body>, ExecError> {
        let out = match feature {
            Feature::Primitive(p) => vec![self.primitive(p)?],
            Feature::Sketch { plane, entities } => {
                let frame = self.resolve_plane(plane)?;
                self.sketches.insert(id, SketchDef { frame, entities: entities.clone() });
                Vec::new()
            }
            Feature::Extrude { profile, direction, depth, op, target, draft_angle } => {
                if draft_angle.is_some_and(|x| x.abs() > 1.0e-12) {
                    return Err(ExecError::unsupported("drafted extrusion is not lowered yet"));
                }
                let sheets = self.profile_sheets(profile)?;
                let dir = normalized(*direction)?;
                let path = Vec3::new(dir.x * *depth, dir.y * *depth, dir.z * *depth);
                let mut solids = Vec::with_capacity(sheets.len());
                for item in sheets {
                    solids.push(ProfileSolid {
                        body: item.sheet.extrude(path).map_err(pk)?,
                        depth: item.depth,
                        parent: item.parent,
                    });
                }
                let tools = compose_profile_solids(solids)?;
                self.apply_new_body_op(*op, target.as_ref(), tools)?
            }
            Feature::Revolve { profile, axis_origin, axis_dir, angle, op, target } => {
                let sheets = self.profile_sheets(profile)?;
                let mut solids = Vec::with_capacity(sheets.len());
                for item in sheets {
                    solids.push(ProfileSolid {
                        body: item.sheet.spin(v3(*axis_origin), v3(*axis_dir), *angle).map_err(pk)?,
                        depth: item.depth,
                        parent: item.parent,
                    });
                }
                let tools = compose_profile_solids(solids)?;
                self.apply_new_body_op(*op, target.as_ref(), tools)?
            }
            Feature::Sweep { .. } => {
                return Err(ExecError::unsupported(
                    "general path sweep needs PK_BODY_make_swept_body wrapper in parasolid-rs",
                ));
            }
            Feature::Loft { .. } => {
                return Err(ExecError::unsupported(
                    "loft needs PK_BODY_make_lofted_body wrapper in parasolid-rs",
                ));
            }
            Feature::Boolean { kind, target, tools, keep_tools } => {
                let target_body = self.one_body(target)?.copy().map_err(pk)?;
                let mut tool_bodies = self.resolve_bodies_many(tools)?;
                let mut tool_copies = Vec::new();
                for b in tool_bodies.drain(..) { tool_copies.push(b.copy().map_err(pk)?); }
                let mut result = match kind {
                    BooleanKind::Union => target_body.unite(tool_copies).map_err(pk)?,
                    BooleanKind::Subtract => target_body.subtract(tool_copies).map_err(pk)?,
                    BooleanKind::Intersect => target_body.intersect(tool_copies).map_err(pk)?,
                };
                if *keep_tools {
                    for q in tools {
                        for b in self.resolve_bodies(q)? { result.push(b.copy().map_err(pk)?); }
                    }
                }
                result
            }
            Feature::Fillet { edges, radius } => {
                let (body, selected) = self.copy_body_and_edges(edges)?;
                body.fillet_edges(&selected, *radius).map_err(pk)?;
                vec![body]
            }
            Feature::Chamfer { edges, width, second_width, angle } => {
                if angle.is_some() {
                    return Err(ExecError::unsupported("angle chamfer is not lowered yet"));
                }
                let (body, selected) = self.copy_body_and_edges(edges)?;
                body.chamfer_edges(&selected, *width, *second_width).map_err(pk)?;
                vec![body]
            }
            Feature::Hole { targets, points, direction, diameter, depth, counterbore, countersink } => {
                let mut target = self.one_body(targets)?.copy().map_err(pk)?;
                let points = if points.is_empty() {
                    vec![default_hole_point(&target)?]
                } else {
                    points.clone()
                };
                for point in points {
                    let mut cutters = vec![make_cylinder_cutter(point, *direction, *diameter * 0.5, *depth)?];
                    if let Some((d, h)) = counterbore {
                        cutters.push(make_cylinder_cutter(point, *direction, *d * 0.5, *h)?);
                    }
                    if let Some((d, angle)) = countersink {
                        cutters.push(make_countersink_cutter(point, *direction, *d * 0.5, *diameter * 0.5, *angle)?);
                    }
                    let mut result = target.subtract(cutters).map_err(pk)?;
                    target = result.drain(..).next().ok_or_else(|| ExecError::failed("hole subtraction produced no body"))?;
                }
                vec![target]
            }
            Feature::Shell { bodies, remove_faces, thickness } => {
                if !matches!(remove_faces, Selector::Empty) {
                    return Err(ExecError::unsupported(
                        "pierced shell requires the PK_BODY_hollow_2 options wrapper",
                    ));
                }
                let body = self.one_body(bodies)?.copy().map_err(pk)?;
                body.hollow(*thickness).map_err(pk)?;
                vec![body]
            }
            Feature::Transform { entities, transform, copy: _ } => {
                let mut out = Vec::new();
                for src in self.resolve_bodies(entities)? {
                    let body = src.copy().map_err(pk)?;
                    apply_transform(&body, transform)?;
                    out.push(body);
                }
                out
            }
            Feature::Mirror { entities, origin, normal } => {
                let t = Transform::reflection(v3(*origin), v3(*normal)).map_err(pk)?;
                let mut out = Vec::new();
                for src in self.resolve_bodies(entities)? {
                    out.push(src.copy().map_err(pk)?);
                    let mirrored = src.copy().map_err(pk)?;
                    mirrored.transform(&t).map_err(pk)?;
                    out.push(mirrored);
                }
                out
            }
            Feature::CircularPattern { entities, axis_origin, axis_dir, count, angle } => {
                let sources = self.resolve_bodies(entities)?;
                let mut out = Vec::new();
                for i in 0..*count {
                    let theta = *angle * (i as f64) / (*count as f64);
                    let t = Transform::rotation(v3(*axis_origin), v3(*axis_dir), theta).map_err(pk)?;
                    for src in &sources {
                        let b = src.copy().map_err(pk)?;
                        b.transform(&t).map_err(pk)?;
                        out.push(b);
                    }
                }
                out
            }
            Feature::DeleteBodies { .. } => Vec::new(),
            Feature::ConstructionPlane { .. } | Feature::ConstructionPoint { .. } => Vec::new(),
            Feature::OpaqueCadfs { op, .. } => {
                return Err(ExecError::unsupported(format!("opaque CADFS operation {op}")));
            }
        };
        if !out.is_empty() { self.bodies.insert(id, out.clone()); }
        Ok(out)
    }

    fn primitive(&self, p: &Primitive) -> Result<Body, ExecError> {
        match p {
            Primitive::Block { x, y, z } => Body::create_solid_block(*x, *y, *z).map_err(pk),
            Primitive::Cylinder { radius, height } => Body::create_solid_cylinder(*radius, *height).map_err(pk),
            Primitive::Sphere { radius } => Body::create_solid_sphere(*radius).map_err(pk),
            Primitive::Cone { radius, height, semi_angle } => Body::create_solid_cone(*radius, *height, *semi_angle).map_err(pk),
            Primitive::Torus { major_radius, minor_radius } => Body::create_solid_torus(*major_radius, *minor_radius).map_err(pk),
        }
    }

    fn resolve_plane(&self, p: &PlaneRef) -> Result<Frame, ExecError> {
        match p {
            PlaneRef::XY => Ok(Frame::default()),
            PlaneRef::YZ => Ok(Frame { origin: IrVec3::default(), normal: IrVec3::new(1.0, 0.0, 0.0), x_dir: IrVec3::new(0.0, 1.0, 0.0) }),
            PlaneRef::ZX => Ok(Frame { origin: IrVec3::default(), normal: IrVec3::new(0.0, 1.0, 0.0), x_dir: IrVec3::new(0.0, 0.0, 1.0) }),
            PlaneRef::Frame(f) => Ok(*f),
            PlaneRef::Face(_) => Err(ExecError::unsupported("face-derived sketch planes need a face-frame query")),
            PlaneRef::RawCadfs(raw) => Err(ExecError::unsupported(format!("unresolved CADFS sketch plane: {raw}"))),
        }
    }

    fn profile_sheets(&self, selector: &Selector) -> Result<Vec<ProfileSheet>, ExecError> {
        let id = selector_feature(selector).ok_or_else(|| ExecError::unsupported("profile selector does not identify one feature"))?;
        let sketch = self.sketches.get(&id).ok_or_else(|| ExecError::failed(format!("feature {id} is not a sketch")))?;
        build_sketch_sheets(sketch)
    }

    fn apply_new_body_op(&self, op: NewBodyOp, target: Option<&Selector>, tools: Vec<Body>) -> Result<Vec<Body>, ExecError> {
        if matches!(op, NewBodyOp::New) { return Ok(tools); }
        let target = self.one_body(target.ok_or_else(|| ExecError::failed("boolean-style feature has no target"))?)?.copy().map_err(pk)?;
        match op {
            NewBodyOp::New => Ok(tools),
            NewBodyOp::Add => target.unite(tools).map_err(pk),
            NewBodyOp::Remove => target.subtract(tools).map_err(pk),
            NewBodyOp::Intersect => target.intersect(tools).map_err(pk),
        }
    }

    fn resolve_bodies_many(&self, selectors: &[Selector]) -> Result<Vec<Body>, ExecError> {
        let mut out = Vec::new();
        for q in selectors { out.extend(self.resolve_bodies(q)?); }
        Ok(out)
    }

    fn resolve_bodies(&self, q: &Selector) -> Result<Vec<Body>, ExecError> {
        match q {
            Selector::Body(id) | Selector::AllEdges(id) | Selector::AllFaces(id) |
            Selector::EdgeIndex { feature: id, .. } | Selector::FaceIndex { feature: id, .. } |
            Selector::CreatedBy { feature: id, .. } => self.bodies.get(id).cloned().ok_or_else(|| ExecError::failed(format!("no body output for feature {id}"))),
            Selector::Union(xs) => self.resolve_bodies_many(xs),
            Selector::Empty => Ok(Vec::new()),
            Selector::RawCadfs(raw) => Err(ExecError::unsupported(format!("unresolved selector {raw}"))),
        }
    }

    fn one_body(&self, q: &Selector) -> Result<Body, ExecError> {
        self.resolve_bodies(q)?.into_iter().next().ok_or_else(|| ExecError::failed("selector resolved to no bodies"))
    }

    fn copy_body_and_edges(&self, q: &Selector) -> Result<(Body, Vec<Edge>), ExecError> {
        let id = selector_feature(q).ok_or_else(|| ExecError::unsupported("edge selector does not identify one feature"))?;
        let src = self.bodies.get(&id).and_then(|x| x.first()).ok_or_else(|| ExecError::failed(format!("feature {id} has no body")))?;
        let body = src.copy().map_err(pk)?;
        let all = body.edges().map_err(pk)?;
        let selected = match q {
            Selector::EdgeIndex { index, .. } => vec![*all.get(*index).ok_or_else(|| ExecError::failed(format!("edge index {index} out of range")))?],
            Selector::Empty => Vec::new(),
            Selector::RawCadfs(raw) => return Err(ExecError::unsupported(format!("unresolved edge selector {raw}"))),
            _ => all,
        };
        Ok((body, selected))
    }

    fn export(&self, step: usize, bodies: &[Body]) -> Result<Option<String>, ExecError> {
        let Some(dir) = &self.export_dir else { return Ok(None); };
        if bodies.is_empty() { return Ok(None); }
        fs::create_dir_all(dir).map_err(|e| ExecError::failed(e.to_string()))?;
        let key = format!("step_{step:04}");
        parasolid::fileio::transmit(bodies, &key).map_err(pk)?;
        Ok(Some(format!("{key}.xmt_txt")))
    }
}

#[derive(Debug)]
struct ExecError { unsupported: bool, message: String }
impl ExecError {
    fn unsupported(message: impl Into<String>) -> Self { Self { unsupported: true, message: message.into() } }
    fn failed(message: impl Into<String>) -> Self { Self { unsupported: false, message: message.into() } }
}
fn pk(e: parasolid::PsError) -> ExecError { ExecError::failed(e.to_string()) }

fn selector_feature(q: &Selector) -> Option<FeatureId> {
    match q {
        Selector::Body(id) | Selector::AllEdges(id) | Selector::AllFaces(id) => Some(*id),
        Selector::CreatedBy { feature, .. } | Selector::EdgeIndex { feature, .. } | Selector::FaceIndex { feature, .. } => Some(*feature),
        Selector::Union(xs) if xs.len() == 1 => selector_feature(&xs[0]),
        _ => None,
    }
}

fn v3(v: IrVec3) -> Vec3 { Vec3::new(v.x, v.y, v.z) }
fn normalized(v: IrVec3) -> Result<IrVec3, ExecError> { v.normalized().ok_or_else(|| ExecError::failed("zero-length direction")) }

fn cross(a: IrVec3, b: IrVec3) -> IrVec3 { IrVec3::new(a.y*b.z-a.z*b.y, a.z*b.x-a.x*b.z, a.x*b.y-a.y*b.x) }
fn dot(a: IrVec3, b: IrVec3) -> f64 { a.x*b.x+a.y*b.y+a.z*b.z }
fn add(a: IrVec3, b: IrVec3) -> IrVec3 { IrVec3::new(a.x+b.x,a.y+b.y,a.z+b.z) }
fn mul(a: IrVec3, k: f64) -> IrVec3 { IrVec3::new(a.x*k,a.y*k,a.z*k) }

fn axis2(frame: Frame, local_origin: IrVec2) -> Result<Axis2, ExecError> {
    let n = normalized(frame.normal)?;
    let x = normalized(frame.x_dir)?;
    let y = normalized(cross(n, x))?;
    let origin = add(frame.origin, add(mul(x, local_origin.x), mul(y, local_origin.y)));
    Ok(Axis2::new(v3(origin), v3(n), v3(x)))
}

fn local_world(frame: Frame, p: IrVec2) -> Result<IrVec3, ExecError> {
    let n = normalized(frame.normal)?;
    let x = normalized(frame.x_dir)?;
    let y = normalized(cross(n, x))?;
    Ok(add(frame.origin, add(mul(x, p.x), mul(y, p.y))))
}

#[derive(Clone)]
enum LoopDef {
    Circle { center: IrVec2, radius: f64 },
    Ellipse { center: IrVec2, major: IrVec2, major_radius: f64, minor_radius: f64 },
    Chain(Vec<SketchEntity>),
}

#[derive(Clone, Copy)]
struct LoopNesting {
    depth: usize,
    parent: Option<usize>,
}

struct ProfileSheet {
    sheet: Body,
    depth: usize,
    parent: Option<usize>,
}

struct ProfileSolid {
    body: Body,
    depth: usize,
    parent: Option<usize>,
}

fn build_sketch_sheets(sketch: &SketchDef) -> Result<Vec<ProfileSheet>, ExecError> {
    let loops = collect_loops(&sketch.entities)?;
    if loops.is_empty() {
        return Err(ExecError::failed("sketch contains no closed non-construction loops"));
    }
    let nesting = classify_loop_nesting(&loops)?;
    loops
        .iter()
        .zip(nesting)
        .map(|(lp, nesting)| {
            Ok(ProfileSheet {
                sheet: build_loop_sheet(sketch.frame, lp)?,
                depth: nesting.depth,
                parent: nesting.parent,
            })
        })
        .collect()
}

/// Turn profile-loop solids into the material components represented by a sketch.
/// Every even-depth loop is material. Its immediate odd-depth children are holes.
/// An even-depth island inside a hole is therefore returned as its own material
/// component, matching ordinary sketch-region semantics instead of accidentally
/// unioning disconnected islands into one body.
fn compose_profile_solids(solids: Vec<ProfileSolid>) -> Result<Vec<Body>, ExecError> {
    let meta: Vec<(usize, Option<usize>)> = solids.iter().map(|x| (x.depth, x.parent)).collect();
    let mut bodies: Vec<Option<Body>> = solids.into_iter().map(|x| Some(x.body)).collect();
    let mut out = Vec::new();

    for i in 0..bodies.len() {
        if meta[i].0 % 2 != 0 {
            continue;
        }
        let mut material = bodies[i]
            .take()
            .ok_or_else(|| ExecError::failed("profile material loop was consumed twice"))?;
        let child_holes: Vec<usize> = meta
            .iter()
            .enumerate()
            .filter_map(|(j, (depth, parent))| {
                (*parent == Some(i) && depth % 2 == 1).then_some(j)
            })
            .collect();
        if !child_holes.is_empty() {
            let mut cutters = Vec::with_capacity(child_holes.len());
            for j in child_holes {
                cutters.push(
                    bodies[j]
                        .take()
                        .ok_or_else(|| ExecError::failed("profile hole loop was consumed twice"))?,
                );
            }
            let mut result = material.subtract(cutters).map_err(pk)?;
            if result.is_empty() {
                return Err(ExecError::failed("profile hole subtraction removed all material"));
            }
            out.append(&mut result);
        } else {
            out.push(material);
        }
    }
    Ok(out)
}

fn collect_loops(entities: &[SketchEntity]) -> Result<Vec<LoopDef>, ExecError> {
    let mut loops = Vec::new();
    let mut open = Vec::new();
    for e in entities {
        match e {
            SketchEntity::Circle { center, radius, construction: false } => loops.push(LoopDef::Circle { center: *center, radius: *radius }),
            SketchEntity::Ellipse { center, major, major_radius, minor_radius, construction: false } => loops.push(LoopDef::Ellipse { center: *center, major: *major, major_radius: *major_radius, minor_radius: *minor_radius }),
            SketchEntity::Line { construction: false, .. } | SketchEntity::Arc { construction: false, .. } | SketchEntity::Spline { construction: false, .. } => open.push(e.clone()),
            SketchEntity::RawCadfs(raw) => return Err(ExecError::unsupported(format!("raw sketch entity: {raw}"))),
            _ => {}
        }
    }
    while !open.is_empty() {
        let mut chain = vec![open.remove(0)];
        let start = entity_start(&chain[0]).ok_or_else(|| ExecError::unsupported("sketch entity has no endpoint"))?;
        let mut end = entity_end(&chain[0]).ok_or_else(|| ExecError::unsupported("sketch entity has no endpoint"))?;
        while distance2(start, end) > 1.0e-10 {
            let Some((idx, reverse)) = open.iter().enumerate().find_map(|(i, e)| {
                let a=entity_start(e)?; let b=entity_end(e)?;
                if distance2(a,end)<1.0e-10 {Some((i,false))} else if distance2(b,end)<1.0e-10 {Some((i,true))} else {None}
            }) else { return Err(ExecError::failed("sketch has an open/non-connectable chain")); };
            let mut e = open.remove(idx);
            if reverse { e = reverse_entity(e)?; }
            end = entity_end(&e).unwrap();
            chain.push(e);
            if chain.len() > entities.len()+1 { return Err(ExecError::failed("sketch loop assembly did not converge")); }
        }
        loops.push(LoopDef::Chain(chain));
    }
    Ok(loops)
}

fn entity_start(e: &SketchEntity) -> Option<IrVec2> {
    match e {
        SketchEntity::Line { a, .. } => Some(*a),
        SketchEntity::Arc { center, radius, start_angle, .. } => Some(IrVec2::new(center.x+radius*start_angle.cos(),center.y+radius*start_angle.sin())),
        SketchEntity::Spline { control_points, .. } => control_points.first().copied(),
        _ => None,
    }
}
fn entity_end(e: &SketchEntity) -> Option<IrVec2> {
    match e {
        SketchEntity::Line { b, .. } => Some(*b),
        SketchEntity::Arc { center, radius, end_angle, .. } => Some(IrVec2::new(center.x+radius*end_angle.cos(),center.y+radius*end_angle.sin())),
        SketchEntity::Spline { control_points, .. } => control_points.last().copied(),
        _ => None,
    }
}
fn reverse_entity(e: SketchEntity) -> Result<SketchEntity, ExecError> {
    Ok(match e {
        SketchEntity::Line { a,b,construction } => SketchEntity::Line { a:b,b:a,construction },
        SketchEntity::Arc { center,radius,start_angle,end_angle,construction } => SketchEntity::Arc { center,radius,start_angle:end_angle,end_angle:start_angle,construction },
        SketchEntity::Spline { degree,mut control_points,closed,construction } => { control_points.reverse(); SketchEntity::Spline { degree,control_points,closed,construction } },
        _ => return Err(ExecError::unsupported("cannot reverse sketch entity")),
    })
}
fn distance2(a: IrVec2,b: IrVec2)->f64{let x=a.x-b.x;let y=a.y-b.y;x*x+y*y}


fn classify_loop_nesting(loops: &[LoopDef]) -> Result<Vec<LoopNesting>, ExecError> {
    let polygons: Result<Vec<Vec<IrVec2>>, ExecError> = loops.iter().map(approx_loop_polygon).collect();
    let polygons = polygons?;
    let samples: Result<Vec<IrVec2>, ExecError> = polygons.iter().map(|p| interior_point(p)).collect();
    let samples = samples?;
    let areas: Vec<f64> = polygons.iter().map(|p| polygon_area(p).abs()).collect();

    for i in 0..polygons.len() {
        for j in (i + 1)..polygons.len() {
            if polygon_boundaries_intersect(&polygons[i], &polygons[j]) {
                return Err(ExecError::unsupported(
                    "sketch loops overlap or touch; profile nesting is intentionally not guessed",
                ));
            }
        }
    }

    let mut parents = vec![None; loops.len()];
    for i in 0..loops.len() {
        let mut containers: Vec<usize> = (0..loops.len())
            .filter(|&j| j != i && point_in_polygon(samples[i], &polygons[j]))
            .collect();
        containers.sort_by(|&a, &b| areas[a].total_cmp(&areas[b]));
        parents[i] = containers.first().copied();
    }

    let mut out = Vec::with_capacity(loops.len());
    for i in 0..loops.len() {
        let mut depth = 0usize;
        let mut cursor = parents[i];
        let mut guard = 0usize;
        while let Some(parent) = cursor {
            depth += 1;
            guard += 1;
            if guard > loops.len() {
                return Err(ExecError::failed("cycle detected in sketch loop nesting"));
            }
            cursor = parents[parent];
        }
        out.push(LoopNesting { depth, parent: parents[i] });
    }
    Ok(out)
}

fn approx_loop_polygon(lp: &LoopDef) -> Result<Vec<IrVec2>, ExecError> {
    const FULL_SAMPLES: usize = 96;
    let mut out = Vec::new();
    match lp {
        LoopDef::Circle { center, radius } => {
            for i in 0..FULL_SAMPLES {
                let t = std::f64::consts::TAU * i as f64 / FULL_SAMPLES as f64;
                out.push(IrVec2::new(center.x + radius * t.cos(), center.y + radius * t.sin()));
            }
        }
        LoopDef::Ellipse { center, major, major_radius, minor_radius } => {
            let mlen = (major.x * major.x + major.y * major.y).sqrt();
            if mlen <= 1.0e-12 {
                return Err(ExecError::failed("ellipse has a zero-length major direction"));
            }
            let ux = major.x / mlen;
            let uy = major.y / mlen;
            let vx = -uy;
            let vy = ux;
            for i in 0..FULL_SAMPLES {
                let t = std::f64::consts::TAU * i as f64 / FULL_SAMPLES as f64;
                out.push(IrVec2::new(
                    center.x + ux * major_radius * t.cos() + vx * minor_radius * t.sin(),
                    center.y + uy * major_radius * t.cos() + vy * minor_radius * t.sin(),
                ));
            }
        }
        LoopDef::Chain(chain) => {
            for entity in chain {
                match entity {
                    SketchEntity::Line { a, .. } => out.push(*a),
                    SketchEntity::Arc { center, radius, start_angle, end_angle, .. } => {
                        let span = end_angle - start_angle;
                        let n = ((span.abs() / std::f64::consts::TAU) * FULL_SAMPLES as f64)
                            .ceil()
                            .max(4.0) as usize;
                        for i in 0..n {
                            let t = start_angle + span * i as f64 / n as f64;
                            out.push(IrVec2::new(center.x + radius * t.cos(), center.y + radius * t.sin()));
                        }
                    }
                    SketchEntity::Spline { control_points, .. } => {
                        // The control polygon is conservative enough for ordinary CADFS
                        // nesting. We still reject touching/overlapping polygons rather
                        // than pretending this approximation is an exact intersection test.
                        out.extend(control_points.iter().copied());
                    }
                    _ => return Err(ExecError::unsupported("cannot classify this sketch loop for nesting")),
                }
            }
        }
    }
    out.dedup_by(|a, b| distance2(*a, *b) <= 1.0e-20);
    if out.len() < 3 {
        return Err(ExecError::failed("sketch loop has fewer than three distinct polygon samples"));
    }
    Ok(out)
}

fn polygon_area(p: &[IrVec2]) -> f64 {
    let mut twice = 0.0;
    for i in 0..p.len() {
        let a = p[i];
        let b = p[(i + 1) % p.len()];
        twice += a.x * b.y - b.x * a.y;
    }
    0.5 * twice
}

fn point_in_polygon(q: IrVec2, p: &[IrVec2]) -> bool {
    let mut inside = false;
    let mut j = p.len() - 1;
    for i in 0..p.len() {
        let a = p[i];
        let b = p[j];
        let crosses = (a.y > q.y) != (b.y > q.y)
            && q.x < (b.x - a.x) * (q.y - a.y) / (b.y - a.y) + a.x;
        if crosses {
            inside = !inside;
        }
        j = i;
    }
    inside
}

fn interior_point(p: &[IrVec2]) -> Result<IrVec2, ExecError> {
    let mut candidates = Vec::new();
    let signed = polygon_area(p);
    if signed.abs() <= 1.0e-14 {
        return Err(ExecError::failed("sketch loop has near-zero projected area"));
    }
    let mut cx = 0.0;
    let mut cy = 0.0;
    let mut denom = 0.0;
    for i in 0..p.len() {
        let a = p[i];
        let b = p[(i + 1) % p.len()];
        let cross = a.x * b.y - b.x * a.y;
        cx += (a.x + b.x) * cross;
        cy += (a.y + b.y) * cross;
        denom += cross;
    }
    if denom.abs() > 1.0e-14 {
        candidates.push(IrVec2::new(cx / (3.0 * denom), cy / (3.0 * denom)));
    }
    let avg = IrVec2::new(
        p.iter().map(|x| x.x).sum::<f64>() / p.len() as f64,
        p.iter().map(|x| x.y).sum::<f64>() / p.len() as f64,
    );
    candidates.push(avg);
    for i in 0..p.len() {
        let a = p[i];
        let b = p[(i + 1) % p.len()];
        let midpoint = IrVec2::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5);
        candidates.push(IrVec2::new(
            midpoint.x * 0.999 + avg.x * 0.001,
            midpoint.y * 0.999 + avg.y * 0.001,
        ));
    }
    candidates
        .into_iter()
        .find(|q| point_in_polygon(*q, p))
        .ok_or_else(|| ExecError::unsupported("could not find a robust interior point for a concave sketch loop"))
}

fn polygon_boundaries_intersect(a: &[IrVec2], b: &[IrVec2]) -> bool {
    for i in 0..a.len() {
        let a0 = a[i];
        let a1 = a[(i + 1) % a.len()];
        for j in 0..b.len() {
            let b0 = b[j];
            let b1 = b[(j + 1) % b.len()];
            if segments_intersect(a0, a1, b0, b1) {
                return true;
            }
        }
    }
    false
}

fn segments_intersect(a: IrVec2, b: IrVec2, c: IrVec2, d: IrVec2) -> bool {
    fn orient(a: IrVec2, b: IrVec2, c: IrVec2) -> f64 {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    }
    let o1 = orient(a, b, c);
    let o2 = orient(a, b, d);
    let o3 = orient(c, d, a);
    let o4 = orient(c, d, b);
    const EPS: f64 = 1.0e-10;
    if o1.abs() <= EPS || o2.abs() <= EPS || o3.abs() <= EPS || o4.abs() <= EPS {
        // Treat touching/near-touching as intersection: the point of this check is
        // to avoid silently guessing ambiguous region topology.
        let minmax = |x: f64, y: f64| (x.min(y), x.max(y));
        let (ax0, ax1) = minmax(a.x, b.x);
        let (ay0, ay1) = minmax(a.y, b.y);
        let (cx0, cx1) = minmax(c.x, d.x);
        let (cy0, cy1) = minmax(c.y, d.y);
        if ax1 + EPS >= cx0 && cx1 + EPS >= ax0 && ay1 + EPS >= cy0 && cy1 + EPS >= ay0 {
            return true;
        }
    }
    (o1 > 0.0) != (o2 > 0.0) && (o3 > 0.0) != (o4 > 0.0)
}

fn build_loop_sheet(frame: Frame, lp: &LoopDef) -> Result<Body, ExecError> {
    match lp {
        LoopDef::Circle { center, radius } => Body::create_sheet_circle(*radius, axis2(frame,*center)?).map_err(pk),
        LoopDef::Ellipse { center, major, major_radius, minor_radius } => {
            let mut a = axis2(frame,*center)?;
            let major3 = local_world(Frame { origin: IrVec3::default(), ..frame }, *major)?;
            let m = normalized(major3)?;
            a.ref_direction = v3(m);
            let c = Curve::ellipse(a,*major_radius,*minor_radius).map_err(pk)?;
            let wire = c.make_wire_body((0.0,std::f64::consts::TAU)).map_err(pk)?;
            let edges = wire.edges().map_err(pk)?;
            Edge::make_planar_sheet(&edges,a).map_err(pk)
        }
        LoopDef::Chain(chain) => {
            let mut edges = Vec::new();
            for e in chain {
                let curve_body = sketch_entity_wire(frame,e)?;
                edges.extend(curve_body.edges().map_err(pk)?);
            }
            let plane = axis2(frame,IrVec2::new(0.0,0.0))?;
            Edge::make_planar_sheet(&edges,plane).map_err(pk)
        }
    }
}

fn sketch_entity_wire(frame: Frame, e: &SketchEntity) -> Result<Body, ExecError> {
    match e {
        SketchEntity::Line { a,b,.. } => {
            let aw=local_world(frame,*a)?; let bw=local_world(frame,*b)?;
            let d=IrVec3::new(bw.x-aw.x,bw.y-aw.y,bw.z-aw.z); let len=d.norm(); let dir=normalized(d)?;
            Curve::line(v3(aw),v3(dir)).map_err(pk)?.make_wire_body((0.0,len)).map_err(pk)
        }
        SketchEntity::Arc { center,radius,start_angle,end_angle,.. } => {
            Curve::circle(axis2(frame,*center)?,*radius).map_err(pk)?.make_wire_body((*start_angle,*end_angle)).map_err(pk)
        }
        SketchEntity::Spline { degree,control_points,closed,.. } => {
            if *closed && control_points.first()!=control_points.last() {
                return Err(ExecError::unsupported("closed spline without repeated endpoint needs periodic B-curve construction"));
            }
            let cps: Result<Vec<Vec3>,_> = control_points.iter().map(|p|local_world(frame,*p).map(v3)).collect();
            let cps=cps?; let d=usize::from(*degree).min(cps.len().saturating_sub(1));
            if d<1 || cps.len()<2 {return Err(ExecError::failed("spline has too few control points"));}
            let (knots,mult)=clamped_knots(cps.len(),d);
            let c=Curve::bcurve(d as i32,&cps,&knots,&mult).map_err(pk)?;
            c.make_wire_body(c.interval().map_err(pk)?).map_err(pk)
        }
        _ => Err(ExecError::unsupported("unsupported sketch wire entity")),
    }
}

fn clamped_knots(n:usize,degree:usize)->(Vec<f64>,Vec<i32>){
    let interior=n.saturating_sub(degree+1); let mut knots=vec![0.0]; let mut mult=vec![(degree+1) as i32];
    for i in 0..interior {knots.push((i+1) as f64/(interior+1) as f64);mult.push(1);}
    knots.push(1.0);mult.push((degree+1) as i32);(knots,mult)
}

fn apply_transform(body:&Body,t:&TransformKind)->Result<(),ExecError>{
    let tr=match t{
        TransformKind::Translate(v)=>Transform::translation(v.x,v.y,v.z),
        TransformKind::Rotate{origin,axis,angle}=>Transform::rotation(v3(*origin),v3(*axis),*angle),
        TransformKind::UniformScale{center,factor}=>Transform::scale_about(*factor,v3(*center)),
        TransformKind::Reflect{origin,normal}=>Transform::reflection(v3(*origin),v3(*normal)),
    }.map_err(pk)?;body.transform(&tr).map_err(pk)
}

fn orient_z(body:&Body,direction:IrVec3)->Result<(),ExecError>{
    let d=normalized(direction)?;let z=IrVec3::new(0.0,0.0,1.0);let dp=dot(z,d).clamp(-1.0,1.0);
    if dp>1.0-1e-12{return Ok(())}let(axis,angle)=if dp< -1.0+1e-12{(IrVec3::new(1.0,0.0,0.0),std::f64::consts::PI)}else{(normalized(cross(z,d))?,dp.acos())};
    let r=Transform::rotation(Vec3::zero(),v3(axis),angle).map_err(pk)?;body.transform(&r).map_err(pk)
}
fn translate_to(body:&Body,p:IrVec3)->Result<(),ExecError>{let t=Transform::translation(p.x,p.y,p.z).map_err(pk)?;body.transform(&t).map_err(pk)}
fn make_cylinder_cutter(point:IrVec3,direction:IrVec3,radius:f64,depth:f64)->Result<Body,ExecError>{let b=Body::create_solid_cylinder(radius,depth).map_err(pk)?;orient_z(&b,direction)?;translate_to(&b,point)?;Ok(b)}
fn make_countersink_cutter(point:IrVec3,direction:IrVec3,outer_r:f64,inner_r:f64,angle:f64)->Result<Body,ExecError>{let delta=(outer_r-inner_r).max(1e-8);let h=(delta/(angle.abs()*0.5).tan().abs().max(1e-8)).max(1e-8);let semi=-((outer_r-inner_r)/h).atan();let b=Body::create_solid_cone(outer_r,h,semi).map_err(pk)?;orient_z(&b,direction)?;translate_to(&b,point)?;Ok(b)}
fn default_hole_point(body:&Body)->Result<IrVec3,ExecError>{let b=body.bounding_box().map_err(pk)?;Ok(IrVec3::new((b.min.x+b.max.x)*0.5,(b.min.y+b.max.y)*0.5,b.max.z))}

fn snapshot(step:usize,id:FeatureId,kind:&str,status:StepStatus,message:String,bodies:&[Body],artifact:Option<String>)->Snapshot{
    let mut s=Snapshot{step,feature_id:id,feature_kind:kind.into(),status,valid:status==StepStatus::Success,bodies:bodies.len(),regions:0,shells:0,faces:0,edges:0,vertices:0,volume:Some(0.0),area:Some(0.0),bbox_min:None,bbox_max:None,artifact,message};
    for b in bodies {
        match b.check(){Ok(f)=>{if !f.is_empty(){s.valid=false;let prefix=if s.message.is_empty(){""}else{"; "};s.message=format!("{}{prefix}Parasolid check: {} fault(s)",s.message,f.len());}},Err(e)=>{s.valid=false;let prefix=if s.message.is_empty(){""}else{"; "};s.message=format!("{}{prefix}check failed: {e}",s.message);}}
        if let Ok(t)=b.topology_summary(){s.regions+=t.regions;s.shells+=t.shells;s.faces+=t.faces;s.edges+=t.edges;s.vertices+=t.vertices;}
        if let Ok(m)=b.mass_props(){s.volume=Some(s.volume.unwrap_or(0.0)+m.amount);s.area=Some(s.area.unwrap_or(0.0)+m.periphery);}
        if let Ok(bb)=b.bounding_box(){s.bbox_min=Some(match s.bbox_min{None=>IrVec3::new(bb.min.x,bb.min.y,bb.min.z),Some(x)=>IrVec3::new(x.x.min(bb.min.x),x.y.min(bb.min.y),x.z.min(bb.min.z))});s.bbox_max=Some(match s.bbox_max{None=>IrVec3::new(bb.max.x,bb.max.y,bb.max.z),Some(x)=>IrVec3::new(x.x.max(bb.max.x),x.y.max(bb.max.y),x.z.max(bb.max.z))});}
    }
    if bodies.is_empty(){s.volume=None;s.area=None;}
    s
}

fn parse_args()->Result<(PathBuf,PathBuf,Option<PathBuf>,bool),String>{let a:Vec<String>=env::args().skip(1).collect();let get=|k:&str|a.iter().position(|x|x==k).and_then(|i|a.get(i+1)).map(PathBuf::from);let input=get("--input").ok_or("--input required")?;let trace=get("--trace").ok_or("--trace required")?;let export=get("--export-dir");let continue_unsupported=a.iter().any(|x|x=="--continue-unsupported");Ok((input,trace,export,continue_unsupported))}

fn run()->Result<i32,String>{
    let(input,trace_path,export_dir,continue_unsupported)=parse_args()?;let program=Program::read(&input)?;program.validate().map_err(|e|format!("invalid IR: {e:?}"))?;
    if let Some(d)=&export_dir{fs::create_dir_all(d).map_err(|e|e.to_string())?;}
    let fru=FrustrumConfig::new().base_dir(export_dir.clone().unwrap_or_else(||env::current_dir().unwrap_or_else(|_|PathBuf::from("."))));
    let session=Session::start(SessionConfig::new().frustrum(fru).check_arguments(true).general_topology(true)).map_err(|e|e.to_string())?;
    let version=session.kernel_version().map(|v|format!("{}.{}.{}",v.0,v.1,v.2)).unwrap_or_else(|_|"unknown".into());
    let mut trace=Trace{backend:"parasolid-rs".into(),backend_version:version,program_name:program.name.clone(),metadata:Vec::new(),snapshots:Vec::new()};
    trace.metadata.push(("input".into(),input.display().to_string()));
    let mut exec=Executor::new(export_dir);
    let mut last_bodies:Vec<Body>=Vec::new();let mut exit=0;
    for(i,node)in program.features.iter().enumerate(){
        match exec.execute(node.id,&node.feature){
            Ok(bodies)=>{if !bodies.is_empty(){last_bodies=bodies.clone();}let artifact=exec.export(i,&last_bodies).unwrap_or(None);let s=snapshot(i,node.id,node.feature.kind(),StepStatus::Success,String::new(),&last_bodies,artifact);let valid=s.valid;trace.snapshots.push(s);if !valid{exit=1;break;}}
            Err(e)=>{let status=if e.unsupported{StepStatus::Unsupported}else{StepStatus::Failed};trace.snapshots.push(snapshot(i,node.id,node.feature.kind(),status,e.message,&last_bodies,None));if !(e.unsupported&&continue_unsupported){exit=1;break;}}
        }
    }
    trace.write(&trace_path)?;drop(session);Ok(exit)
}

fn main(){match run(){Ok(code)=>std::process::exit(code),Err(e)=>{eprintln!("brepbloom-parasolid-runner: {e}");std::process::exit(2)}}}
