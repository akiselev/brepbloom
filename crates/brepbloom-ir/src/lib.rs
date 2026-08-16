//! Kernel-independent CAD construction-program IR.
//!
//! BrepBloom generates *programs*, not raw B-reps.  A backend such as
//! `parasolid-rs` executes these programs and is the authority on geometric
//! validity.  Keeping the IR independent of a kernel lets the corpus miner,
//! mutator, reducer, and ML data pipeline run without a CAD license.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::Path;
use std::str::FromStr;

pub type FeatureId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

impl Vec2 {
    #[must_use]
    pub const fn new(x: f64, y: f64) -> Self { Self { x, y } }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    #[must_use]
    pub const fn new(x: f64, y: f64, z: f64) -> Self { Self { x, y, z } }

    #[must_use]
    pub fn norm(self) -> f64 { (self.x * self.x + self.y * self.y + self.z * self.z).sqrt() }

    #[must_use]
    pub fn normalized(self) -> Option<Self> {
        let n = self.norm();
        (n > 0.0 && n.is_finite()).then(|| Self::new(self.x / n, self.y / n, self.z / n))
    }

    #[must_use]
    pub fn is_finite(self) -> bool { self.x.is_finite() && self.y.is_finite() && self.z.is_finite() }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub origin: Vec3,
    pub normal: Vec3,
    pub x_dir: Vec3,
}

impl Default for Frame {
    fn default() -> Self {
        Self { origin: Vec3::default(), normal: Vec3::new(0.0, 0.0, 1.0), x_dir: Vec3::new(1.0, 0.0, 0.0) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntityKind { Body, Face, Edge, Vertex }

impl EntityKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self { Self::Body => "body", Self::Face => "face", Self::Edge => "edge", Self::Vertex => "vertex" }
    }
}

impl FromStr for EntityKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s { "body" => Ok(Self::Body), "face" => Ok(Self::Face), "edge" => Ok(Self::Edge), "vertex" => Ok(Self::Vertex), _ => Err(format!("unknown entity kind {s}")) }
    }
}

/// A topology query. `RawCadfs` is intentionally retained: importing the corpus
/// must be lossless even before every Onshape query operator has a native form.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Selector {
    Body(FeatureId),
    CreatedBy { feature: FeatureId, kind: EntityKind },
    AllEdges(FeatureId),
    AllFaces(FeatureId),
    EdgeIndex { feature: FeatureId, index: usize },
    FaceIndex { feature: FeatureId, index: usize },
    Union(Vec<Selector>),
    RawCadfs(String),
    Empty,
}

impl Selector {
    pub fn dependencies(&self, out: &mut BTreeSet<FeatureId>) {
        match self {
            Self::Body(id) | Self::AllEdges(id) | Self::AllFaces(id) => { out.insert(*id); }
            Self::CreatedBy { feature, .. } | Self::EdgeIndex { feature, .. } | Self::FaceIndex { feature, .. } => { out.insert(*feature); }
            Self::Union(xs) => xs.iter().for_each(|s| s.dependencies(out)),
            Self::RawCadfs(_) | Self::Empty => {}
        }
    }

    #[must_use]
    pub fn remap(&self, ids: &BTreeMap<FeatureId, FeatureId>, fallback_body: Option<FeatureId>) -> Self {
        let map = |id: &FeatureId| ids.get(id).copied().or(fallback_body).unwrap_or(*id);
        match self {
            Self::Body(id) => Self::Body(map(id)),
            Self::CreatedBy { feature, kind } => Self::CreatedBy { feature: map(feature), kind: *kind },
            Self::AllEdges(id) => Self::AllEdges(map(id)),
            Self::AllFaces(id) => Self::AllFaces(map(id)),
            Self::EdgeIndex { feature, index } => Self::EdgeIndex { feature: map(feature), index: *index },
            Self::FaceIndex { feature, index } => Self::FaceIndex { feature: map(feature), index: *index },
            Self::Union(xs) => Self::Union(xs.iter().map(|s| s.remap(ids, fallback_body)).collect()),
            Self::RawCadfs(s) => Self::RawCadfs(s.clone()),
            Self::Empty => Self::Empty,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlaneRef {
    XY,
    YZ,
    ZX,
    Frame(Frame),
    Face(Selector),
    RawCadfs(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum SketchEntity {
    Line { a: Vec2, b: Vec2, construction: bool },
    Circle { center: Vec2, radius: f64, construction: bool },
    Arc { center: Vec2, radius: f64, start_angle: f64, end_angle: f64, construction: bool },
    Ellipse { center: Vec2, major: Vec2, major_radius: f64, minor_radius: f64, construction: bool },
    Spline { degree: u8, control_points: Vec<Vec2>, closed: bool, construction: bool },
    Point(Vec2),
    RawCadfs(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BooleanKind { Union, Subtract, Intersect }

impl BooleanKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str { match self { Self::Union => "union", Self::Subtract => "subtract", Self::Intersect => "intersect" } }
}

impl FromStr for BooleanKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> { match s { "union" => Ok(Self::Union), "subtract" => Ok(Self::Subtract), "intersect" => Ok(Self::Intersect), _ => Err(format!("bad boolean kind {s}")) } }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NewBodyOp { New, Add, Remove, Intersect }

impl NewBodyOp {
    #[must_use]
    pub const fn as_str(self) -> &'static str { match self { Self::New => "new", Self::Add => "add", Self::Remove => "remove", Self::Intersect => "intersect" } }
}

impl FromStr for NewBodyOp {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> { match s { "new" => Ok(Self::New), "add" => Ok(Self::Add), "remove" => Ok(Self::Remove), "intersect" => Ok(Self::Intersect), _ => Err(format!("bad body op {s}")) } }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    Block { x: f64, y: f64, z: f64 },
    Cylinder { radius: f64, height: f64 },
    Sphere { radius: f64 },
    Cone { radius: f64, height: f64, semi_angle: f64 },
    Torus { major_radius: f64, minor_radius: f64 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum TransformKind {
    Translate(Vec3),
    Rotate { origin: Vec3, axis: Vec3, angle: f64 },
    UniformScale { center: Vec3, factor: f64 },
    Reflect { origin: Vec3, normal: Vec3 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Feature {
    Primitive(Primitive),
    Sketch { plane: PlaneRef, entities: Vec<SketchEntity> },
    Extrude { profile: Selector, direction: Vec3, depth: f64, op: NewBodyOp, target: Option<Selector>, draft_angle: Option<f64> },
    Revolve { profile: Selector, axis_origin: Vec3, axis_dir: Vec3, angle: f64, op: NewBodyOp, target: Option<Selector> },
    Sweep { profile: Selector, path: Selector, op: NewBodyOp, target: Option<Selector> },
    Loft { profiles: Vec<Selector>, guides: Vec<Selector>, make_solid: bool, op: NewBodyOp, target: Option<Selector> },
    Boolean { kind: BooleanKind, target: Selector, tools: Vec<Selector>, keep_tools: bool },
    Fillet { edges: Selector, radius: f64 },
    Chamfer { edges: Selector, width: f64, second_width: Option<f64>, angle: Option<f64> },
    Hole { targets: Selector, points: Vec<Vec3>, direction: Vec3, diameter: f64, depth: f64, counterbore: Option<(f64, f64)>, countersink: Option<(f64, f64)> },
    Shell { bodies: Selector, remove_faces: Selector, thickness: f64 },
    Transform { entities: Selector, transform: TransformKind, copy: bool },
    Mirror { entities: Selector, origin: Vec3, normal: Vec3 },
    CircularPattern { entities: Selector, axis_origin: Vec3, axis_dir: Vec3, count: u32, angle: f64 },
    DeleteBodies { entities: Selector },
    ConstructionPlane { frame: Frame },
    ConstructionPoint { point: Vec3 },
    /// Lossless escape hatch for a recognized or future CADFS operation.
    OpaqueCadfs { op: String, raw: String },
}

impl Feature {
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Primitive(_) => "primitive", Self::Sketch { .. } => "sketch", Self::Extrude { .. } => "extrude",
            Self::Revolve { .. } => "revolve", Self::Sweep { .. } => "sweep", Self::Loft { .. } => "loft",
            Self::Boolean { .. } => "boolean", Self::Fillet { .. } => "fillet", Self::Chamfer { .. } => "chamfer",
            Self::Hole { .. } => "hole", Self::Shell { .. } => "shell", Self::Transform { .. } => "transform",
            Self::Mirror { .. } => "mirror", Self::CircularPattern { .. } => "circular_pattern", Self::DeleteBodies { .. } => "delete_bodies",
            Self::ConstructionPlane { .. } => "construction_plane", Self::ConstructionPoint { .. } => "construction_point",
            Self::OpaqueCadfs { .. } => "opaque_cadfs",
        }
    }

    pub fn dependencies(&self) -> BTreeSet<FeatureId> {
        let mut out = BTreeSet::new();
        let mut add = |s: &Selector| s.dependencies(&mut out);
        match self {
            Self::Sketch { plane: PlaneRef::Face(s), .. } => add(s),
            Self::Extrude { profile, target, .. } | Self::Revolve { profile, target, .. } => { add(profile); if let Some(s) = target { add(s); } }
            Self::Sweep { profile, path, target, .. } => { add(profile); add(path); if let Some(s) = target { add(s); } }
            Self::Loft { profiles, guides, target, .. } => { profiles.iter().for_each(&mut add); guides.iter().for_each(&mut add); if let Some(s) = target { add(s); } }
            Self::Boolean { target, tools, .. } => { add(target); tools.iter().for_each(&mut add); }
            Self::Fillet { edges, .. } | Self::Chamfer { edges, .. } => add(edges),
            Self::Hole { targets, .. } => add(targets),
            Self::Shell { bodies, remove_faces, .. } => { add(bodies); add(remove_faces); }
            Self::Transform { entities, .. } | Self::Mirror { entities, .. } | Self::CircularPattern { entities, .. } | Self::DeleteBodies { entities } => add(entities),
            Self::Primitive(_) | Self::Sketch { .. } | Self::ConstructionPlane { .. } | Self::ConstructionPoint { .. } | Self::OpaqueCadfs { .. } => {}
        }
        out
    }

    #[must_use]
    pub fn remap(&self, ids: &BTreeMap<FeatureId, FeatureId>, fallback_body: Option<FeatureId>) -> Self {
        let s = |x: &Selector| x.remap(ids, fallback_body);
        match self {
            Self::Primitive(x) => Self::Primitive(x.clone()),
            Self::Sketch { plane, entities } => Self::Sketch { plane: match plane { PlaneRef::Face(q) => PlaneRef::Face(s(q)), p => p.clone() }, entities: entities.clone() },
            Self::Extrude { profile, direction, depth, op, target, draft_angle } => Self::Extrude { profile: s(profile), direction: *direction, depth: *depth, op: *op, target: target.as_ref().map(s), draft_angle: *draft_angle },
            Self::Revolve { profile, axis_origin, axis_dir, angle, op, target } => Self::Revolve { profile: s(profile), axis_origin: *axis_origin, axis_dir: *axis_dir, angle: *angle, op: *op, target: target.as_ref().map(s) },
            Self::Sweep { profile, path, op, target } => Self::Sweep { profile: s(profile), path: s(path), op: *op, target: target.as_ref().map(s) },
            Self::Loft { profiles, guides, make_solid, op, target } => Self::Loft { profiles: profiles.iter().map(s).collect(), guides: guides.iter().map(s).collect(), make_solid: *make_solid, op: *op, target: target.as_ref().map(s) },
            Self::Boolean { kind, target, tools, keep_tools } => Self::Boolean { kind: *kind, target: s(target), tools: tools.iter().map(s).collect(), keep_tools: *keep_tools },
            Self::Fillet { edges, radius } => Self::Fillet { edges: s(edges), radius: *radius },
            Self::Chamfer { edges, width, second_width, angle } => Self::Chamfer { edges: s(edges), width: *width, second_width: *second_width, angle: *angle },
            Self::Hole { targets, points, direction, diameter, depth, counterbore, countersink } => Self::Hole { targets: s(targets), points: points.clone(), direction: *direction, diameter: *diameter, depth: *depth, counterbore: *counterbore, countersink: *countersink },
            Self::Shell { bodies, remove_faces, thickness } => Self::Shell { bodies: s(bodies), remove_faces: s(remove_faces), thickness: *thickness },
            Self::Transform { entities, transform, copy } => Self::Transform { entities: s(entities), transform: transform.clone(), copy: *copy },
            Self::Mirror { entities, origin, normal } => Self::Mirror { entities: s(entities), origin: *origin, normal: *normal },
            Self::CircularPattern { entities, axis_origin, axis_dir, count, angle } => Self::CircularPattern { entities: s(entities), axis_origin: *axis_origin, axis_dir: *axis_dir, count: *count, angle: *angle },
            Self::DeleteBodies { entities } => Self::DeleteBodies { entities: s(entities) },
            Self::ConstructionPlane { frame } => Self::ConstructionPlane { frame: *frame },
            Self::ConstructionPoint { point } => Self::ConstructionPoint { point: *point },
            Self::OpaqueCadfs { op, raw } => Self::OpaqueCadfs { op: op.clone(), raw: raw.clone() },
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FeatureNode {
    pub id: FeatureId,
    pub name: String,
    pub feature: Feature,
    pub provenance: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Program {
    pub name: String,
    pub source: Option<String>,
    pub metadata: BTreeMap<String, String>,
    pub features: Vec<FeatureNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationError { pub feature: Option<FeatureId>, pub message: String }

impl Display for ValidationError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        match self.feature { Some(id) => write!(f, "feature {id}: {}", self.message), None => f.write_str(&self.message) }
    }
}

impl std::error::Error for ValidationError {}

impl Program {
    #[must_use]
    pub fn next_id(&self) -> FeatureId { self.features.iter().map(|n| n.id).max().unwrap_or(0) + 1 }

    #[must_use]
    pub fn last_body_feature(&self) -> Option<FeatureId> {
        self.features.iter().rev().find(|n| !matches!(n.feature, Feature::Sketch { .. } | Feature::ConstructionPlane { .. } | Feature::ConstructionPoint { .. } | Feature::DeleteBodies { .. })).map(|n| n.id)
    }

    #[must_use]
    pub fn node(&self, id: FeatureId) -> Option<&FeatureNode> { self.features.iter().find(|n| n.id == id) }

    pub fn validate(&self) -> Result<(), Vec<ValidationError>> {
        let mut errors = Vec::new();
        let mut seen = BTreeSet::new();
        for node in &self.features {
            if !seen.insert(node.id) { errors.push(ValidationError { feature: Some(node.id), message: "duplicate feature id".into() }); }
            for dep in node.feature.dependencies() {
                if dep >= node.id || !seen.contains(&dep) {
                    errors.push(ValidationError { feature: Some(node.id), message: format!("dependency {dep} does not refer to an earlier feature") });
                }
            }
            validate_feature(node, &mut errors);
        }
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }

    #[must_use]
    pub fn prefix(&self, len: usize) -> Self {
        let mut p = self.clone(); p.features.truncate(len.min(p.features.len())); p
    }

    pub fn write(&self, path: impl AsRef<Path>) -> Result<(), String> { fs::write(path, self.encode()).map_err(|e| e.to_string()) }
    pub fn read(path: impl AsRef<Path>) -> Result<Self, String> { Self::decode(&fs::read_to_string(path).map_err(|e| e.to_string())?) }

    #[must_use]
    pub fn encode(&self) -> String {
        let mut out = String::from("BBP/1\n");
        out.push_str(&format!("META\tname={}\n", esc(&self.name)));
        if let Some(src) = &self.source { out.push_str(&format!("META\tsource={}\n", esc(src))); }
        for (k, v) in &self.metadata { out.push_str(&format!("META\t{}={}\n", esc(k), esc(v))); }
        for node in &self.features { out.push_str(&encode_node(node)); out.push('\n'); }
        out
    }

    pub fn decode(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some("BBP/1") { return Err("missing BBP/1 header".into()); }
        let mut p = Program::default();
        for (lineno, line) in lines.enumerate() {
            if line.trim().is_empty() || line.starts_with('#') { continue; }
            if let Some(rest) = line.strip_prefix("META\t") {
                let (k, v) = split_kv(rest).ok_or_else(|| format!("line {}: bad META", lineno + 2))?;
                let k = unesc(k)?; let v = unesc(v)?;
                match k.as_str() { "name" => p.name = v, "source" => p.source = Some(v), _ => { p.metadata.insert(k, v); } }
            } else if line.starts_with("FEATURE\t") {
                p.features.push(decode_node(line).map_err(|e| format!("line {}: {e}", lineno + 2))?);
            } else { return Err(format!("line {}: unknown record", lineno + 2)); }
        }
        Ok(p)
    }
}

fn validate_feature(node: &FeatureNode, errors: &mut Vec<ValidationError>) {
    let err = |errors: &mut Vec<ValidationError>, msg: &str| errors.push(ValidationError { feature: Some(node.id), message: msg.into() });
    let positive = |x: f64| x.is_finite() && x > 0.0;
    match &node.feature {
        Feature::Primitive(Primitive::Block { x, y, z }) if !positive(*x) || !positive(*y) || !positive(*z) => err(errors, "block dimensions must be positive"),
        Feature::Primitive(Primitive::Cylinder { radius, height }) if !positive(*radius) || !positive(*height) => err(errors, "cylinder dimensions must be positive"),
        Feature::Primitive(Primitive::Sphere { radius }) if !positive(*radius) => err(errors, "sphere radius must be positive"),
        Feature::Primitive(Primitive::Cone { radius, height, semi_angle }) if !positive(*radius) || !positive(*height) || !semi_angle.is_finite() => err(errors, "invalid cone parameters"),
        Feature::Primitive(Primitive::Torus { major_radius, minor_radius }) if !positive(*major_radius) || !positive(*minor_radius) || major_radius <= minor_radius => err(errors, "torus requires major_radius > minor_radius > 0"),
        Feature::Sketch { entities, .. } if entities.is_empty() => err(errors, "sketch must contain entities"),
        Feature::Extrude { direction, depth, .. } if !direction.is_finite() || direction.norm() == 0.0 || !positive(*depth) => err(errors, "invalid extrude direction/depth"),
        Feature::Revolve { axis_dir, angle, .. } if !axis_dir.is_finite() || axis_dir.norm() == 0.0 || !angle.is_finite() || *angle == 0.0 => err(errors, "invalid revolve axis/angle"),
        Feature::Fillet { radius, .. } if !positive(*radius) => err(errors, "fillet radius must be positive"),
        Feature::Chamfer { width, .. } if !positive(*width) => err(errors, "chamfer width must be positive"),
        Feature::Hole { diameter, depth, direction, .. } if !positive(*diameter) || !positive(*depth) || direction.norm() == 0.0 => err(errors, "invalid hole dimensions/direction"),
        Feature::Shell { thickness, .. } if !positive(*thickness) => err(errors, "shell thickness must be positive"),
        Feature::CircularPattern { count, angle, axis_dir, .. } if *count < 2 || !angle.is_finite() || axis_dir.norm() == 0.0 => err(errors, "invalid circular pattern"),
        _ => {}
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complexity {
    pub feature_count: usize,
    pub sketch_entity_count: usize,
    pub boolean_count: usize,
    pub blend_count: usize,
    pub pattern_instances: usize,
    pub dependency_depth: usize,
    pub opaque_count: usize,
    pub nominal_score: f64,
}

impl Program {
    #[must_use]
    pub fn complexity(&self) -> Complexity {
        let mut c = Complexity { feature_count: self.features.len(), ..Complexity::default() };
        let mut depths: BTreeMap<FeatureId, usize> = BTreeMap::new();
        for n in &self.features {
            match &n.feature {
                Feature::Sketch { entities, .. } => c.sketch_entity_count += entities.len(),
                Feature::Boolean { .. } => c.boolean_count += 1,
                Feature::Fillet { .. } | Feature::Chamfer { .. } => c.blend_count += 1,
                Feature::CircularPattern { count, .. } => c.pattern_instances += *count as usize,
                Feature::OpaqueCadfs { .. } => c.opaque_count += 1,
                _ => {}
            }
            let d = n.feature.dependencies().iter().filter_map(|id| depths.get(id)).copied().max().unwrap_or(0) + 1;
            depths.insert(n.id, d); c.dependency_depth = c.dependency_depth.max(d);
        }
        c.nominal_score = c.feature_count as f64 + 0.25 * c.sketch_entity_count as f64 + 2.0 * c.boolean_count as f64 + 1.5 * c.blend_count as f64 + 0.2 * c.pattern_instances as f64 + c.dependency_depth as f64;
        c
    }
}

fn encode_node(n: &FeatureNode) -> String {
    let mut f = vec![format!("id={}", n.id), format!("name={}", esc(&n.name)), format!("kind={}", n.feature.kind())];
    match &n.feature {
        Feature::Primitive(p) => match p {
            Primitive::Block { x, y, z } => { f.push("shape=block".into()); f.push(format!("x={x}")); f.push(format!("y={y}")); f.push(format!("z={z}")); }
            Primitive::Cylinder { radius, height } => { f.push("shape=cylinder".into()); f.push(format!("radius={radius}")); f.push(format!("height={height}")); }
            Primitive::Sphere { radius } => { f.push("shape=sphere".into()); f.push(format!("radius={radius}")); }
            Primitive::Cone { radius, height, semi_angle } => { f.push("shape=cone".into()); f.push(format!("radius={radius}")); f.push(format!("height={height}")); f.push(format!("semi_angle={semi_angle}")); }
            Primitive::Torus { major_radius, minor_radius } => { f.push("shape=torus".into()); f.push(format!("major={major_radius}")); f.push(format!("minor={minor_radius}")); }
        },
        Feature::Sketch { plane, entities } => { f.push(format!("plane={}", esc(&enc_plane(plane)))); f.push(format!("entities={}", esc(&entities.iter().map(enc_sketch_entity).collect::<Vec<_>>().join(";")))); }
        Feature::Extrude { profile, direction, depth, op, target, draft_angle } => { f.push(kvs("profile", &enc_selector(profile))); f.push(kvs("direction", &enc_v3(*direction))); f.push(format!("depth={depth}")); f.push(format!("op={}", op.as_str())); opt_sel(&mut f, "target", target); if let Some(x) = draft_angle { f.push(format!("draft={x}")); } }
        Feature::Revolve { profile, axis_origin, axis_dir, angle, op, target } => { f.push(kvs("profile", &enc_selector(profile))); f.push(kvs("origin", &enc_v3(*axis_origin))); f.push(kvs("axis", &enc_v3(*axis_dir))); f.push(format!("angle={angle}")); f.push(format!("op={}", op.as_str())); opt_sel(&mut f, "target", target); }
        Feature::Sweep { profile, path, op, target } => { f.push(kvs("profile", &enc_selector(profile))); f.push(kvs("path", &enc_selector(path))); f.push(format!("op={}", op.as_str())); opt_sel(&mut f, "target", target); }
        Feature::Loft { profiles, guides, make_solid, op, target } => { f.push(kvs("profiles", &profiles.iter().map(enc_selector).collect::<Vec<_>>().join("|"))); f.push(kvs("guides", &guides.iter().map(enc_selector).collect::<Vec<_>>().join("|"))); f.push(format!("solid={make_solid}")); f.push(format!("op={}", op.as_str())); opt_sel(&mut f, "target", target); }
        Feature::Boolean { kind, target, tools, keep_tools } => { f.push(format!("boolean={}", kind.as_str())); f.push(kvs("target", &enc_selector(target))); f.push(kvs("tools", &tools.iter().map(enc_selector).collect::<Vec<_>>().join("|"))); f.push(format!("keep={keep_tools}")); }
        Feature::Fillet { edges, radius } => { f.push(kvs("edges", &enc_selector(edges))); f.push(format!("radius={radius}")); }
        Feature::Chamfer { edges, width, second_width, angle } => { f.push(kvs("edges", &enc_selector(edges))); f.push(format!("width={width}")); if let Some(x)=second_width { f.push(format!("width2={x}")); } if let Some(x)=angle { f.push(format!("angle={x}")); } }
        Feature::Hole { targets, points, direction, diameter, depth, counterbore, countersink } => { f.push(kvs("targets", &enc_selector(targets))); f.push(kvs("points", &points.iter().map(|p| enc_v3(*p)).collect::<Vec<_>>().join("|"))); f.push(kvs("direction", &enc_v3(*direction))); f.push(format!("diameter={diameter}")); f.push(format!("depth={depth}")); if let Some((d,h))=counterbore { f.push(format!("counterbore={d},{h}")); } if let Some((d,a))=countersink { f.push(format!("countersink={d},{a}")); } }
        Feature::Shell { bodies, remove_faces, thickness } => { f.push(kvs("bodies", &enc_selector(bodies))); f.push(kvs("remove_faces", &enc_selector(remove_faces))); f.push(format!("thickness={thickness}")); }
        Feature::Transform { entities, transform, copy } => { f.push(kvs("entities", &enc_selector(entities))); f.push(kvs("transform", &enc_transform(transform))); f.push(format!("copy={copy}")); }
        Feature::Mirror { entities, origin, normal } => { f.push(kvs("entities", &enc_selector(entities))); f.push(kvs("origin", &enc_v3(*origin))); f.push(kvs("normal", &enc_v3(*normal))); }
        Feature::CircularPattern { entities, axis_origin, axis_dir, count, angle } => { f.push(kvs("entities", &enc_selector(entities))); f.push(kvs("origin", &enc_v3(*axis_origin))); f.push(kvs("axis", &enc_v3(*axis_dir))); f.push(format!("count={count}")); f.push(format!("angle={angle}")); }
        Feature::DeleteBodies { entities } => f.push(kvs("entities", &enc_selector(entities))),
        Feature::ConstructionPlane { frame } => f.push(kvs("frame", &enc_frame(*frame))),
        Feature::ConstructionPoint { point } => f.push(kvs("point", &enc_v3(*point))),
        Feature::OpaqueCadfs { op, raw } => { f.push(kvs("op", op)); f.push(kvs("raw", raw)); }
    }
    for (k,v) in &n.provenance { f.push(format!("prov.{}={}", esc(k), esc(v))); }
    format!("FEATURE\t{}", f.join("\t"))
}

fn decode_node(line: &str) -> Result<FeatureNode, String> {
    let fields = parse_fields(line.strip_prefix("FEATURE\t").ok_or("not FEATURE")?)?;
    let id = req(&fields,"id")?.parse().map_err(|_|"bad id")?; let name = unesc(req(&fields,"name")?)?; let kind=req(&fields,"kind")?;
    let sel = |k:&str| -> Result<Selector,String> { dec_selector(&unesc(req(&fields,k)?)?) };
    let opt_s = |k:&str| -> Result<Option<Selector>,String> { fields.get(k).map(|x| unesc(x).and_then(|y| dec_selector(&y))).transpose() };
    let num = |k:&str| -> Result<f64,String> { req(&fields,k)?.parse().map_err(|_|format!("bad number {k}")) };
    let feature = match kind {
        "primitive" => match req(&fields,"shape")? { "block"=>Feature::Primitive(Primitive::Block{x:num("x")?,y:num("y")?,z:num("z")?}), "cylinder"=>Feature::Primitive(Primitive::Cylinder{radius:num("radius")?,height:num("height")?}), "sphere"=>Feature::Primitive(Primitive::Sphere{radius:num("radius")?}), "cone"=>Feature::Primitive(Primitive::Cone{radius:num("radius")?,height:num("height")?,semi_angle:num("semi_angle")?}), "torus"=>Feature::Primitive(Primitive::Torus{major_radius:num("major")?,minor_radius:num("minor")?}), x=>return Err(format!("bad primitive {x}")) },
        "sketch" => { let plane=dec_plane(&unesc(req(&fields,"plane")?)?)?; let e=unesc(req(&fields,"entities")?)?; let entities=if e.is_empty(){Vec::new()}else{e.split(';').map(dec_sketch_entity).collect::<Result<Vec<_>,_>>()?}; Feature::Sketch{plane,entities} },
        "extrude" => Feature::Extrude{profile:sel("profile")?,direction:dec_v3(&unesc(req(&fields,"direction")?)?)?,depth:num("depth")?,op:req(&fields,"op")?.parse()?,target:opt_s("target")?,draft_angle:fields.get("draft").map(|x|x.parse().map_err(|_|"bad draft".to_string())).transpose()?},
        "revolve" => Feature::Revolve{profile:sel("profile")?,axis_origin:dec_v3(&unesc(req(&fields,"origin")?)?)?,axis_dir:dec_v3(&unesc(req(&fields,"axis")?)?)?,angle:num("angle")?,op:req(&fields,"op")?.parse()?,target:opt_s("target")?},
        "sweep" => Feature::Sweep{profile:sel("profile")?,path:sel("path")?,op:req(&fields,"op")?.parse()?,target:opt_s("target")?},
        "loft" => { let ps=dec_sel_list(&unesc(req(&fields,"profiles")?)?)?; let gs=dec_sel_list(&unesc(req(&fields,"guides")?)?)?; Feature::Loft{profiles:ps,guides:gs,make_solid:parse_bool(req(&fields,"solid")?)?,op:req(&fields,"op")?.parse()?,target:opt_s("target")?} },
        "boolean" => Feature::Boolean{kind:req(&fields,"boolean")?.parse()?,target:sel("target")?,tools:dec_sel_list(&unesc(req(&fields,"tools")?)?)?,keep_tools:parse_bool(req(&fields,"keep")?)?},
        "fillet" => Feature::Fillet{edges:sel("edges")?,radius:num("radius")?},
        "chamfer" => Feature::Chamfer{edges:sel("edges")?,width:num("width")?,second_width:opt_num(&fields,"width2")?,angle:opt_num(&fields,"angle")?},
        "hole" => { let points_s=unesc(req(&fields,"points")?)?; Feature::Hole{targets:sel("targets")?,points:if points_s.is_empty(){Vec::new()}else{points_s.split('|').map(dec_v3).collect::<Result<Vec<_>,_>>()?},direction:dec_v3(&unesc(req(&fields,"direction")?)?)?,diameter:num("diameter")?,depth:num("depth")?,counterbore:opt_pair(&fields,"counterbore")?,countersink:opt_pair(&fields,"countersink")?} },
        "shell" => Feature::Shell{bodies:sel("bodies")?,remove_faces:sel("remove_faces")?,thickness:num("thickness")?},
        "transform" => Feature::Transform{entities:sel("entities")?,transform:dec_transform(&unesc(req(&fields,"transform")?)?)?,copy:parse_bool(req(&fields,"copy")?)?},
        "mirror" => Feature::Mirror{entities:sel("entities")?,origin:dec_v3(&unesc(req(&fields,"origin")?)?)?,normal:dec_v3(&unesc(req(&fields,"normal")?)?)?},
        "circular_pattern" => Feature::CircularPattern{entities:sel("entities")?,axis_origin:dec_v3(&unesc(req(&fields,"origin")?)?)?,axis_dir:dec_v3(&unesc(req(&fields,"axis")?)?)?,count:req(&fields,"count")?.parse().map_err(|_|"bad count")?,angle:num("angle")?},
        "delete_bodies" => Feature::DeleteBodies{entities:sel("entities")?},
        "construction_plane" => Feature::ConstructionPlane{frame:dec_frame(&unesc(req(&fields,"frame")?)?)?},
        "construction_point" => Feature::ConstructionPoint{point:dec_v3(&unesc(req(&fields,"point")?)?)?},
        "opaque_cadfs" => Feature::OpaqueCadfs{op:unesc(req(&fields,"op")?)?,raw:unesc(req(&fields,"raw")?)?},
        x => return Err(format!("unknown feature kind {x}")),
    };
    let mut provenance=BTreeMap::new(); for (k,v) in fields { if let Some(pk)=k.strip_prefix("prov.") { provenance.insert(unesc(pk)?,unesc(&v)?); } }
    Ok(FeatureNode{id,name,feature,provenance})
}

fn req<'a>(m:&'a BTreeMap<String,String>, k:&str)->Result<&'a str,String>{m.get(k).map(String::as_str).ok_or_else(||format!("missing {k}"))}
fn split_kv(s:&str)->Option<(&str,&str)>{s.split_once('=')}
fn parse_fields(s:&str)->Result<BTreeMap<String,String>,String>{let mut m=BTreeMap::new();for p in s.split('\t'){let(k,v)=split_kv(p).ok_or_else(||format!("bad field {p}"))?;m.insert(k.to_string(),v.to_string());}Ok(m)}
fn kvs(k:&str,v:&str)->String{format!("{k}={}",esc(v))}
fn opt_sel(f:&mut Vec<String>,k:&str,v:&Option<Selector>){if let Some(x)=v{f.push(kvs(k,&enc_selector(x)));}}
fn parse_bool(s:&str)->Result<bool,String>{match s{"true"=>Ok(true),"false"=>Ok(false),_=>Err(format!("bad bool {s}"))}}
fn opt_num(m:&BTreeMap<String,String>,k:&str)->Result<Option<f64>,String>{m.get(k).map(|x|x.parse::<f64>().map_err(|_|format!("bad {k}"))).transpose()}
fn opt_pair(m:&BTreeMap<String,String>,k:&str)->Result<Option<(f64,f64)>,String>{m.get(k).map(|x|{let(a,b)=x.split_once(',').ok_or_else(||format!("bad {k}"))?;Ok((a.parse().map_err(|_|format!("bad {k}"))?,b.parse().map_err(|_|format!("bad {k}"))?))}).transpose()}

fn esc(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'%' => out.push_str("%25"),
            b'=' => out.push_str("%3D"),
            b';' => out.push_str("%3B"),
            b'|' => out.push_str("%7C"),
            b'~' => out.push_str("%7E"),
            b'\t' => out.push_str("%09"),
            b'\n' => out.push_str("%0A"),
            b'\r' => out.push_str("%0D"),
            0x20..=0x7e => out.push(char::from(b)),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
fn unesc(s:&str)->Result<String,String>{let b=s.as_bytes();let mut o=Vec::with_capacity(b.len());let mut i=0;while i<b.len(){if b[i]==b'%' {if i+2>=b.len(){return Err("truncated escape".into())} let h=std::str::from_utf8(&b[i+1..i+3]).map_err(|e|e.to_string())?;o.push(u8::from_str_radix(h,16).map_err(|_|"bad escape")?);i+=3;}else{o.push(b[i]);i+=1;}}String::from_utf8(o).map_err(|e|e.to_string())}
fn enc_v2(v:Vec2)->String{format!("{},{}",v.x,v.y)}
fn dec_v2(s:&str)->Result<Vec2,String>{let x:Vec<_>=s.split(',').collect();if x.len()!=2{return Err("bad vec2".into())}Ok(Vec2::new(x[0].parse().map_err(|_|"bad vec2")?,x[1].parse().map_err(|_|"bad vec2")?))}
fn enc_v3(v:Vec3)->String{format!("{},{},{}",v.x,v.y,v.z)}
fn dec_v3(s:&str)->Result<Vec3,String>{let x:Vec<_>=s.split(',').collect();if x.len()!=3{return Err(format!("bad vec3 {s}"))}Ok(Vec3::new(x[0].parse().map_err(|_|"bad vec3")?,x[1].parse().map_err(|_|"bad vec3")?,x[2].parse().map_err(|_|"bad vec3")?))}
fn enc_frame(f:Frame)->String{format!("{}|{}|{}",enc_v3(f.origin),enc_v3(f.normal),enc_v3(f.x_dir))}
fn dec_frame(s:&str)->Result<Frame,String>{let x:Vec<_>=s.split('|').collect();if x.len()!=3{return Err("bad frame".into())}Ok(Frame{origin:dec_v3(x[0])?,normal:dec_v3(x[1])?,x_dir:dec_v3(x[2])?})}
fn enc_plane(p:&PlaneRef)->String{match p{PlaneRef::XY=>"xy".into(),PlaneRef::YZ=>"yz".into(),PlaneRef::ZX=>"zx".into(),PlaneRef::Frame(f)=>format!("frame:{}",enc_frame(*f)),PlaneRef::Face(s)=>format!("face:{}",enc_selector(s)),PlaneRef::RawCadfs(s)=>format!("raw:{}",s)}}
fn dec_plane(s:&str)->Result<PlaneRef,String>{match s{"xy"=>Ok(PlaneRef::XY),"yz"=>Ok(PlaneRef::YZ),"zx"=>Ok(PlaneRef::ZX),_ if s.starts_with("frame:")=>Ok(PlaneRef::Frame(dec_frame(&s[6..])?)),_ if s.starts_with("face:")=>Ok(PlaneRef::Face(dec_selector(&s[5..])?)),_ if s.starts_with("raw:")=>Ok(PlaneRef::RawCadfs(s[4..].to_string())),_=>Err(format!("bad plane {s}"))}}

fn enc_selector(s:&Selector)->String{match s{Selector::Body(id)=>format!("body:{id}"),Selector::CreatedBy{feature,kind}=>format!("created:{feature}:{}",kind.as_str()),Selector::AllEdges(id)=>format!("edges:{id}"),Selector::AllFaces(id)=>format!("faces:{id}"),Selector::EdgeIndex{feature,index}=>format!("edge:{feature}:{index}"),Selector::FaceIndex{feature,index}=>format!("face:{feature}:{index}"),Selector::Union(xs)=>format!("union[{}]",xs.iter().map(enc_selector).collect::<Vec<_>>().join(";")),Selector::RawCadfs(x)=>format!("raw[{}]",esc(x)),Selector::Empty=>"empty".into()}}
fn dec_selector(s:&str)->Result<Selector,String>{if s=="empty"{return Ok(Selector::Empty)}if let Some(x)=s.strip_prefix("body:"){return Ok(Selector::Body(x.parse().map_err(|_|"bad selector")?))}if let Some(x)=s.strip_prefix("edges:"){return Ok(Selector::AllEdges(x.parse().map_err(|_|"bad selector")?))}if let Some(x)=s.strip_prefix("faces:"){return Ok(Selector::AllFaces(x.parse().map_err(|_|"bad selector")?))}if let Some(x)=s.strip_prefix("created:"){let mut p=x.split(':');return Ok(Selector::CreatedBy{feature:p.next().ok_or("bad selector")?.parse().map_err(|_|"bad selector")?,kind:p.next().ok_or("bad selector")?.parse()?})}if let Some(x)=s.strip_prefix("edge:"){let mut p=x.split(':');return Ok(Selector::EdgeIndex{feature:p.next().ok_or("bad selector")?.parse().map_err(|_|"bad selector")?,index:p.next().ok_or("bad selector")?.parse().map_err(|_|"bad selector")?})}if let Some(x)=s.strip_prefix("face:"){let mut p=x.split(':');return Ok(Selector::FaceIndex{feature:p.next().ok_or("bad selector")?.parse().map_err(|_|"bad selector")?,index:p.next().ok_or("bad selector")?.parse().map_err(|_|"bad selector")?})}if s.starts_with("union[")&&s.ends_with(']'){let inner=&s[6..s.len()-1];return Ok(Selector::Union(if inner.is_empty(){Vec::new()}else{inner.split(';').map(dec_selector).collect::<Result<Vec<_>,_>>()?}))}if s.starts_with("raw[")&&s.ends_with(']'){return Ok(Selector::RawCadfs(unesc(&s[4..s.len()-1])?))}Err(format!("bad selector {s}"))}
fn dec_sel_list(s:&str)->Result<Vec<Selector>,String>{if s.is_empty(){Ok(Vec::new())}else{s.split('|').map(dec_selector).collect()}}

fn enc_sketch_entity(e: &SketchEntity) -> String {
    match e {
        SketchEntity::Line { a, b, construction } => format!("line|{}|{}|{}", enc_v2(*a), enc_v2(*b), construction),
        SketchEntity::Circle { center, radius, construction } => format!("circle|{}|{radius}|{construction}", enc_v2(*center)),
        SketchEntity::Arc { center, radius, start_angle, end_angle, construction } => format!("arc|{}|{radius}|{start_angle}|{end_angle}|{construction}", enc_v2(*center)),
        SketchEntity::Ellipse { center, major, major_radius, minor_radius, construction } => format!("ellipse|{}|{}|{major_radius}|{minor_radius}|{construction}", enc_v2(*center), enc_v2(*major)),
        SketchEntity::Spline { degree, control_points, closed, construction } => format!(
            "spline|{degree}|{}|{closed}|{construction}",
            control_points.iter().map(|p| enc_v2(*p)).collect::<Vec<_>>().join("~")
        ),
        SketchEntity::Point(p) => format!("point|{}", enc_v2(*p)),
        // Nested escaping protects the outer ';' entity-list delimiter. The
        // enclosing FEATURE field is escaped once more by encode_node.
        SketchEntity::RawCadfs(raw) => format!("raw|{}", esc(raw)),
    }
}

fn dec_sketch_entity(s: &str) -> Result<SketchEntity, String> {
    let p: Vec<&str> = s.split('|').collect();
    let kind = p.first().copied().ok_or("bad sketch entity")?;
    match kind {
        "line" if p.len() == 4 => Ok(SketchEntity::Line {
            a: dec_v2(p[1])?, b: dec_v2(p[2])?, construction: parse_bool(p[3])?,
        }),
        "circle" if p.len() == 4 => Ok(SketchEntity::Circle {
            center: dec_v2(p[1])?, radius: p[2].parse().map_err(|_| "bad circle radius")?, construction: parse_bool(p[3])?,
        }),
        "arc" if p.len() == 6 => Ok(SketchEntity::Arc {
            center: dec_v2(p[1])?, radius: p[2].parse().map_err(|_| "bad arc radius")?,
            start_angle: p[3].parse().map_err(|_| "bad arc start")?,
            end_angle: p[4].parse().map_err(|_| "bad arc end")?, construction: parse_bool(p[5])?,
        }),
        "ellipse" if p.len() == 6 => Ok(SketchEntity::Ellipse {
            center: dec_v2(p[1])?, major: dec_v2(p[2])?,
            major_radius: p[3].parse().map_err(|_| "bad ellipse major radius")?,
            minor_radius: p[4].parse().map_err(|_| "bad ellipse minor radius")?,
            construction: parse_bool(p[5])?,
        }),
        "spline" if p.len() == 5 => {
            let control_points = if p[2].is_empty() { Vec::new() } else {
                p[2].split('~').map(dec_v2).collect::<Result<Vec<_>, _>>()?
            };
            Ok(SketchEntity::Spline {
                degree: p[1].parse().map_err(|_| "bad spline degree")?, control_points,
                closed: parse_bool(p[3])?, construction: parse_bool(p[4])?,
            })
        }
        "point" if p.len() == 2 => Ok(SketchEntity::Point(dec_v2(p[1])?)),
        "raw" if p.len() == 2 => Ok(SketchEntity::RawCadfs(unesc(p[1])?)),
        _ => Err(format!("bad sketch entity {s}")),
    }
}

fn enc_transform(t:&TransformKind)->String{match t{TransformKind::Translate(v)=>format!("translate:{}",enc_v3(*v)),TransformKind::Rotate{origin,axis,angle}=>format!("rotate:{}|{}|{angle}",enc_v3(*origin),enc_v3(*axis)),TransformKind::UniformScale{center,factor}=>format!("scale:{}|{factor}",enc_v3(*center)),TransformKind::Reflect{origin,normal}=>format!("reflect:{}|{}",enc_v3(*origin),enc_v3(*normal))}}
fn dec_transform(s:&str)->Result<TransformKind,String>{if let Some(x)=s.strip_prefix("translate:"){return Ok(TransformKind::Translate(dec_v3(x)?))}if let Some(x)=s.strip_prefix("rotate:"){let v:Vec<_>=x.split('|').collect();if v.len()!=3{return Err("bad rotate".into())}return Ok(TransformKind::Rotate{origin:dec_v3(v[0])?,axis:dec_v3(v[1])?,angle:v[2].parse().map_err(|_|"bad rotate")?})}if let Some(x)=s.strip_prefix("scale:"){let v:Vec<_>=x.split('|').collect();if v.len()!=2{return Err("bad scale".into())}return Ok(TransformKind::UniformScale{center:dec_v3(v[0])?,factor:v[1].parse().map_err(|_|"bad scale")?})}if let Some(x)=s.strip_prefix("reflect:"){let v:Vec<_>=x.split('|').collect();if v.len()!=2{return Err("bad reflect".into())}return Ok(TransformKind::Reflect{origin:dec_v3(v[0])?,normal:dec_v3(v[1])?})}Err("bad transform".into())}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_program() {
        let mut p=Program{name:"demo".into(),source:Some("unit-test".into()),..Program::default()};
        p.features.push(FeatureNode{id:1,name:"base".into(),feature:Feature::Primitive(Primitive::Block{x:10.0,y:20.0,z:3.0}),provenance:BTreeMap::new()});
        p.features.push(FeatureNode{id:2,name:"round".into(),feature:Feature::Fillet{edges:Selector::AllEdges(1),radius:0.5},provenance:BTreeMap::new()});
        assert!(p.validate().is_ok());
        let q=Program::decode(&p.encode()).unwrap();
        assert_eq!(p,q);
    }

    #[test]
    fn round_trip_complex_sketch_and_raw_selector() {
        let p = Program {
            name: "unicode-λ".into(),
            features: vec![FeatureNode {
                id: 1,
                name: "sketch".into(),
                feature: Feature::Sketch {
                    plane: PlaneRef::XY,
                    entities: vec![
                        SketchEntity::Ellipse { center: Vec2::new(1.0,2.0), major: Vec2::new(1.0,0.0), major_radius: 4.0, minor_radius: 2.0, construction: false },
                        SketchEntity::Spline { degree: 3, control_points: vec![Vec2::new(0.0,0.0),Vec2::new(1.0,2.0),Vec2::new(3.0,0.0)], closed: false, construction: false },
                        SketchEntity::RawCadfs("skFoo(x, {\\\"a\\\": 1}); // λ".into()),
                    ],
                },
                provenance: BTreeMap::new(),
            }],
            ..Program::default()
        };
        assert_eq!(Program::decode(&p.encode()).unwrap(), p);
        let q = Selector::RawCadfs("qUnion([a;b]) λ".into());
        assert_eq!(dec_selector(&enc_selector(&q)).unwrap(), q);
    }

    #[test]
    fn dependency_validation_rejects_future_reference() {
        let p=Program{name:"bad".into(),features:vec![FeatureNode{id:1,name:"x".into(),feature:Feature::Fillet{edges:Selector::AllEdges(2),radius:1.0},provenance:BTreeMap::new()}],..Program::default()};
        assert!(p.validate().is_err());
    }

    #[test]
    fn selector_remap() {
        let s=Selector::Union(vec![Selector::Body(3),Selector::EdgeIndex{feature:3,index:2}]);
        let m=BTreeMap::from([(3,9)]);
        let got=s.remap(&m,None);
        assert_eq!(got,Selector::Union(vec![Selector::Body(9),Selector::EdgeIndex{feature:9,index:2}]));
    }
}
