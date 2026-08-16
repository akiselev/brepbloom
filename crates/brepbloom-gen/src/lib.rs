//! Program-level generation. Geometry validity is delegated to a backend; this
//! crate enforces only syntactic/type/provenance invariants.

use brepbloom_corpus::{CorpusModel, Moments};
use brepbloom_ir::{
    BooleanKind, Feature, FeatureId, FeatureNode, NewBodyOp, PlaneRef, Primitive, Program,
    Selector, SketchEntity, TransformKind, Vec2, Vec3,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy)]
pub struct Rng { state: u64 }
impl Rng {
    #[must_use] pub fn new(seed:u64)->Self{Self{state:if seed==0{0x9e37_79b9_7f4a_7c15}else{seed}}}
    pub fn next_u64(&mut self)->u64{let mut x=self.state;x^=x>>12;x^=x<<25;x^=x>>27;self.state=x;x.wrapping_mul(0x2545_F491_4F6C_DD1D)}
    pub fn f64(&mut self)->f64{(self.next_u64()>>11) as f64*(1.0/((1u64<<53)as f64))}
    pub fn range_usize(&mut self,n:usize)->usize{if n==0{0}else{(self.next_u64()%(n as u64))as usize}}
    pub fn range_f64(&mut self,a:f64,b:f64)->f64{a+(b-a)*self.f64()}
    pub fn bool(&mut self,p:f64)->bool{self.f64()<p.clamp(0.0,1.0)}
    pub fn normal(&mut self)->f64{let u1=self.f64().max(f64::MIN_POSITIVE);let u2=self.f64();(-2.0*u1.ln()).sqrt()*(std::f64::consts::TAU*u2).cos()}
}

#[derive(Debug, Clone, Copy)]
pub struct GenerationConfig {
    pub min_features: usize,
    pub max_features: usize,
    pub target_score: f64,
    pub use_sketch_seed_probability: f64,
    pub adversarial_probability: f64,
}
impl Default for GenerationConfig { fn default()->Self{Self{min_features:12,max_features:48,target_score:45.0,use_sketch_seed_probability:0.6,adversarial_probability:0.1}} }

#[derive(Debug, Clone)]
pub struct ProposalLog { pub feature_id: FeatureId, pub requested_kind:String, pub emitted_kind:String, pub note:String }
#[derive(Debug, Clone)]
pub struct Generated { pub program:Program, pub proposals:Vec<ProposalLog> }

pub struct Generator<'a> { corpus:Option<&'a CorpusModel>, rng:Rng, cfg:GenerationConfig }
impl<'a> Generator<'a> {
    #[must_use] pub fn new(seed:u64,corpus:Option<&'a CorpusModel>,cfg:GenerationConfig)->Self{Self{corpus,rng:Rng::new(seed),cfg}}
    pub fn generate(&mut self,name:&str)->Generated{
        let mut p=Program{name:name.into(),source:Some("BrepBloom generator".into()),..Program::default()};
        p.metadata.insert("seed".into(),self.rng.state.to_string());
        let mut logs=Vec::new(); self.seed_program(&mut p,&mut logs);
        let desired=self.cfg.min_features+self.rng.range_usize(self.cfg.max_features.saturating_sub(self.cfg.min_features)+1);
        while p.features.len()<desired || p.complexity().nominal_score<self.cfg.target_score {
            if p.features.len()>=self.cfg.max_features {break}
            let requested=self.choose_next(&p); let before=p.features.len();
            self.append_kind(&mut p,&requested,&mut logs);
            if p.features.len()==before { self.append_kind(&mut p,"transform",&mut logs); }
        }
        Generated{program:p,proposals:logs}
    }

    fn seed_program(&mut self,p:&mut Program,logs:&mut Vec<ProposalLog>){
        if self.rng.bool(self.cfg.use_sketch_seed_probability){
            let id=1;let (entities,label)=if self.rng.bool(0.65){let w=self.dim("sketch","width",20.0);let h=self.dim("sketch","height",15.0);(vec![
                SketchEntity::Line{a:Vec2::new(-w/2.,-h/2.),b:Vec2::new(w/2.,-h/2.),construction:false},SketchEntity::Line{a:Vec2::new(w/2.,-h/2.),b:Vec2::new(w/2.,h/2.),construction:false},SketchEntity::Line{a:Vec2::new(w/2.,h/2.),b:Vec2::new(-w/2.,h/2.),construction:false},SketchEntity::Line{a:Vec2::new(-w/2.,h/2.),b:Vec2::new(-w/2.,-h/2.),construction:false}],"rectangle") } else { (vec![SketchEntity::Circle{center:Vec2::new(0.,0.),radius:self.dim("primitive","radius",8.0),construction:false}],"circle") };
            p.features.push(node(id,"seed_sketch",Feature::Sketch{plane:PlaneRef::XY,entities}));
            let depth=self.dim("extrude","depth",10.0);p.features.push(node(2,"seed_extrude",Feature::Extrude{profile:Selector::CreatedBy{feature:1,kind:brepbloom_ir::EntityKind::Face},direction:Vec3::new(0.,0.,1.),depth,op:NewBodyOp::New,target:None,draft_angle:None}));
            logs.push(ProposalLog{feature_id:1,requested_kind:"seed".into(),emitted_kind:"sketch".into(),note:label.into()});logs.push(ProposalLog{feature_id:2,requested_kind:"seed".into(),emitted_kind:"extrude".into(),note:"profile seed".into()});
        }else{
            let id=1;let f=match self.rng.range_usize(4){0=>Feature::Primitive(Primitive::Block{x:self.dim("primitive","x",25.),y:self.dim("primitive","y",20.),z:self.dim("primitive","z",10.)}),1=>Feature::Primitive(Primitive::Cylinder{radius:self.dim("primitive","radius",8.),height:self.dim("primitive","height",20.)}),2=>Feature::Primitive(Primitive::Sphere{radius:self.dim("primitive","radius",10.)}),_=>Feature::Primitive(Primitive::Cone{radius:self.dim("primitive","radius",10.),height:self.dim("primitive","height",20.),semi_angle:-0.2})};p.features.push(node(id,"seed",f));logs.push(ProposalLog{feature_id:id,requested_kind:"seed".into(),emitted_kind:"primitive".into(),note:"analytic seed".into()});
        }
    }

    fn choose_next(&mut self, program: &Program) -> String {
        if let Some(corpus) = self.corpus {
            let start = program.features.len().saturating_sub(4);
            let history: Vec<&str> = program.features[start..].iter().map(|n| n.feature.kind()).collect();
            let counts = corpus.next_counts_for_history(&history);
            if !counts.is_empty() {
                return weighted(&mut self.rng, &counts).unwrap_or_else(|| "transform".into());
            }
        }
        let defaults = [
            ("extrude",5u64),("fillet",9),("chamfer",3),("hole",7),("shell",2),
            ("transform",5),("mirror",3),("circular_pattern",5),("boolean",8),("revolve",2),
        ];
        weighted(&mut self.rng, &defaults.iter().map(|(a,b)|(a.to_string(),*b)).collect::<Vec<_>>()).unwrap()
    }

    fn append_kind(&mut self,p:&mut Program,requested:&str,logs:&mut Vec<ProposalLog>){
        let Some(body)=p.last_body_feature() else{return};let mut id=p.next_id();let mut note=String::new();
        let f=match requested {
            "fillet"=>Feature::Fillet{edges:Selector::AllEdges(body),radius:self.dim("fillet","radius",1.0)},
            "chamfer"=>Feature::Chamfer{edges:Selector::AllEdges(body),width:self.dim("chamfer","width",1.0),second_width:None,angle:None},
            "shell"=>Feature::Shell{bodies:Selector::Body(body),remove_faces:Selector::Empty,thickness:self.dim("shell","thickness",1.2)},
            "hole"=>Feature::Hole{targets:Selector::Body(body),points:Vec::new(),direction:Vec3::new(0.,0.,-1.),diameter:self.dim("hole","diameter",4.0),depth:self.dim("hole","depth",12.0),counterbore:None,countersink:None},
            "transform"=>Feature::Transform{entities:Selector::Body(body),transform:if self.rng.bool(0.7){TransformKind::Translate(Vec3::new(self.rng.range_f64(-10.,10.),self.rng.range_f64(-10.,10.),self.rng.range_f64(-4.,4.)))}else{TransformKind::Rotate{origin:Vec3::default(),axis:random_axis(&mut self.rng),angle:self.rng.range_f64(-1.0,1.0)}},copy:false},
            "mirror"=>Feature::Mirror{entities:Selector::Body(body),origin:Vec3::default(),normal:random_axis(&mut self.rng)},
            "circular_pattern"=>Feature::CircularPattern{entities:Selector::Body(body),axis_origin:Vec3::default(),axis_dir:Vec3::new(0.,0.,1.),count:(2+self.rng.range_usize(7)) as u32,angle:std::f64::consts::TAU},
            "boolean"=>{let tool_id=id;let size=self.rng.range_f64(3.,20.);let tool=match self.rng.range_usize(3){0=>Feature::Primitive(Primitive::Cylinder{radius:size*.3,height:size}),1=>Feature::Primitive(Primitive::Sphere{radius:size*.4}),_=>Feature::Primitive(Primitive::Block{x:size,y:size*.7,z:size*.8})};p.features.push(node(tool_id,format!("tool_{tool_id}"),tool));id+=1;note="inserted analytic boolean tool".into();Feature::Boolean{kind:if self.rng.bool(0.65){BooleanKind::Subtract}else{BooleanKind::Union},target:Selector::Body(body),tools:vec![Selector::Body(tool_id)],keep_tools:false}},
            "revolve"=>{note="requested revolve mapped to robust transform unless a profile is available".into();Feature::Transform{entities:Selector::Body(body),transform:TransformKind::Rotate{origin:Vec3::default(),axis:random_axis(&mut self.rng),angle:self.rng.range_f64(-0.8,0.8)},copy:false}},
            "extrude"=>{note="requested repeated extrude mapped to boolean tool; generated solids do not expose a guaranteed planar profile".into();let tool_id=id;let tool=Feature::Primitive(Primitive::Block{x:self.rng.range_f64(3.,15.),y:self.rng.range_f64(3.,15.),z:self.rng.range_f64(2.,12.)});p.features.push(node(tool_id,format!("tool_{tool_id}"),tool));id+=1;Feature::Boolean{kind:BooleanKind::Union,target:Selector::Body(body),tools:vec![Selector::Body(tool_id)],keep_tools:false}},
            _=>{note=format!("unsupported generator template {requested}; emitted transform");Feature::Transform{entities:Selector::Body(body),transform:TransformKind::Translate(Vec3::new(self.rng.range_f64(-3.,3.),0.,0.)),copy:false}}
        };
        let emitted=f.kind().to_string();p.features.push(node(id,format!("gen_{id}"),f));logs.push(ProposalLog{feature_id:id,requested_kind:requested.into(),emitted_kind:emitted,note});
    }
    fn dim(&mut self,op:&str,param:&str,default:f64)->f64{let adversarial=self.rng.bool(self.cfg.adversarial_probability);if let Some(m)=self.corpus.and_then(|c|c.param(op,param)){sample_moments(&mut self.rng,m,default,adversarial)}else{let scale=if adversarial{10f64.powf(self.rng.range_f64(-2.,2.))}else{self.rng.range_f64(.55,1.8)};(default*scale).abs().max(1e-5)}}
}

fn node(id:FeatureId,name:impl Into<String>,feature:Feature)->FeatureNode{FeatureNode{id,name:name.into(),feature,provenance:BTreeMap::new()}}
fn weighted(r:&mut Rng,xs:&[(String,u64)])->Option<String>{let total:u64=xs.iter().map(|x|x.1).sum();if total==0{return None}let mut n=r.next_u64()%total;for(x,w)in xs{if n<*w{return Some(x.clone())}n-=*w}xs.last().map(|x|x.0.clone())}
fn sample_moments(r:&mut Rng,m:Moments,default:f64,adversarial:bool)->f64{if m.n==0{return default}let sd=m.stddev();let mut x=if sd>0.0{m.mean+r.normal()*sd}else{m.mean};if adversarial&&r.bool(.5){x=if r.bool(.5){m.min*.1}else{m.max*3.0}}else if m.max>m.min{x=x.clamp(m.min*.25,m.max*2.0)}x.abs().max(1e-6)}
fn random_axis(r:&mut Rng)->Vec3{match r.range_usize(6){0=>Vec3::new(1.,0.,0.),1=>Vec3::new(0.,1.,0.),2=>Vec3::new(0.,0.,1.),_=>Vec3::new(r.range_f64(-1.,1.),r.range_f64(-1.,1.),r.range_f64(-1.,1.)).normalized().unwrap_or(Vec3::new(0.,0.,1.))}}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationKind {
    Jitter,
    AddFillet,
    AddChamfer,
    AddHole,
    AddShell,
    AddPattern,
    AddBooleanTool,
    Transform,
    DeleteLeaf,
}

#[derive(Debug, Clone)]
pub struct MutationResult {
    pub program: Program,
    pub kind: MutationKind,
    pub description: String,
}

pub fn mutate(input: &Program, kind: MutationKind, seed: u64) -> Result<MutationResult, String> {
    let mut p = input.clone();
    let mut r = Rng::new(seed);
    match kind {
        MutationKind::Jitter => {
            if p.features.is_empty() {
                return Err("empty program".into());
            }
            let i = r.range_usize(p.features.len());
            jitter_feature(&mut p.features[i].feature, &mut r);
            Ok(MutationResult { program: p, kind, description: format!("jittered feature index {i}") })
        }
        MutationKind::DeleteLeaf => {
            let leaves = leaf_indices(&p);
            if leaves.is_empty() {
                return Err("no deletable leaf".into());
            }
            let i = leaves[r.range_usize(leaves.len())];
            let id = p.features[i].id;
            p.features.remove(i);
            repair_dependencies(&mut p);
            Ok(MutationResult { program: p, kind, description: format!("deleted unreferenced feature {id}") })
        }
        MutationKind::AddBooleanTool => {
            let body = p.last_body_feature().ok_or("no body-producing feature")?;
            let tool_id = p.next_id();
            p.features.push(node(
                tool_id,
                format!("mut_tool_{tool_id}"),
                Feature::Primitive(Primitive::Cylinder {
                    radius: r.range_f64(1.0, 8.0),
                    height: r.range_f64(2.0, 20.0),
                }),
            ));
            let boolean_id = tool_id + 1;
            p.features.push(node(
                boolean_id,
                format!("mut_{boolean_id}"),
                Feature::Boolean {
                    kind: BooleanKind::Subtract,
                    target: Selector::Body(body),
                    tools: vec![Selector::Body(tool_id)],
                    keep_tools: false,
                },
            ));
            Ok(MutationResult {
                program: p,
                kind,
                description: format!("inserted tool {tool_id} and subtract {boolean_id}"),
            })
        }
        _ => {
            let body = p.last_body_feature().ok_or("no body-producing feature")?;
            let id = p.next_id();
            let feature = match kind {
                MutationKind::AddFillet => Feature::Fillet {
                    edges: Selector::AllEdges(body),
                    radius: r.range_f64(0.1, 3.0),
                },
                MutationKind::AddChamfer => Feature::Chamfer {
                    edges: Selector::AllEdges(body),
                    width: r.range_f64(0.1, 3.0),
                    second_width: None,
                    angle: None,
                },
                MutationKind::AddHole => Feature::Hole {
                    targets: Selector::Body(body),
                    points: Vec::new(),
                    direction: Vec3::new(0.0, 0.0, -1.0),
                    diameter: r.range_f64(1.0, 8.0),
                    depth: r.range_f64(2.0, 25.0),
                    counterbore: None,
                    countersink: None,
                },
                MutationKind::AddShell => Feature::Shell {
                    bodies: Selector::Body(body),
                    remove_faces: Selector::Empty,
                    thickness: r.range_f64(0.2, 2.0),
                },
                MutationKind::AddPattern => Feature::CircularPattern {
                    entities: Selector::Body(body),
                    axis_origin: Vec3::default(),
                    axis_dir: Vec3::new(0.0, 0.0, 1.0),
                    count: (2 + r.range_usize(7)) as u32,
                    angle: std::f64::consts::TAU,
                },
                MutationKind::Transform => Feature::Transform {
                    entities: Selector::Body(body),
                    transform: TransformKind::Translate(Vec3::new(
                        r.range_f64(-5.0, 5.0),
                        r.range_f64(-5.0, 5.0),
                        r.range_f64(-5.0, 5.0),
                    )),
                    copy: false,
                },
                MutationKind::Jitter | MutationKind::DeleteLeaf | MutationKind::AddBooleanTool => unreachable!(),
            };
            p.features.push(node(id, format!("mut_{id}"), feature));
            Ok(MutationResult { program: p, kind, description: format!("appended {kind:?} as feature {id}") })
        }
    }
}

fn jitter_feature(feature: &mut Feature, rng: &mut Rng) {
    let scale = 10f64.powf(rng.range_f64(-0.2, 0.2));
    match feature {
        Feature::Primitive(Primitive::Block { x, y, z }) => { *x *= scale; *y *= scale; *z *= scale; }
        Feature::Primitive(Primitive::Cylinder { radius, height }) => { *radius *= scale; *height *= scale; }
        Feature::Primitive(Primitive::Sphere { radius }) => *radius *= scale,
        Feature::Primitive(Primitive::Cone { radius, height, .. }) => { *radius *= scale; *height *= scale; }
        Feature::Primitive(Primitive::Torus { major_radius, minor_radius }) => {
            *major_radius *= scale;
            *minor_radius = (*minor_radius * scale).min(*major_radius * 0.8);
        }
        Feature::Extrude { depth, .. } => *depth = (*depth * scale).max(1.0e-6),
        Feature::Revolve { angle, .. } => *angle = (*angle + rng.range_f64(-0.2, 0.2)).clamp(-std::f64::consts::TAU, std::f64::consts::TAU),
        Feature::Fillet { radius, .. } => *radius = (*radius * scale).max(1.0e-6),
        Feature::Chamfer { width, .. } => *width = (*width * scale).max(1.0e-6),
        Feature::Hole { diameter, depth, .. } => { *diameter = (*diameter * scale).max(1.0e-6); *depth = (*depth * scale).max(1.0e-6); }
        Feature::Shell { thickness, .. } => *thickness = (*thickness * scale).max(1.0e-6),
        Feature::CircularPattern { count, .. } => {
            *count = (*count as i32 + if rng.bool(0.5) { 1 } else { -1 }).max(2) as u32;
        }
        _ => {}
    }
}

fn leaf_indices(p: &Program) -> Vec<usize> {
    let mut referenced = BTreeSet::new();
    for n in &p.features {
        referenced.extend(n.feature.dependencies());
    }
    p.features.iter().enumerate().filter_map(|(i,n)| (!referenced.contains(&n.id)).then_some(i)).collect()
}

/// Typed subtree crossover. External dependencies of the donor tail are rebound
/// to the recipient's current body; internal dependencies are remapped exactly.
pub fn crossover(recipient: &Program, donor: &Program, seed: u64) -> Result<Program, String> {
    if donor.features.is_empty() { return Err("empty donor".into()); }
    let mut rng = Rng::new(seed);
    let mut out = recipient.clone();
    let fallback = out.last_body_feature();
    let start = rng.range_usize(donor.features.len());
    let slice = &donor.features[start..];
    let mut ids = BTreeMap::new();
    let mut next = out.next_id();
    for n in slice { ids.insert(n.id, next); next += 1; }
    for n in slice {
        let id = ids[&n.id];
        let mut provenance = n.provenance.clone();
        provenance.insert("brepbloom.crossover_source".into(), donor.name.clone());
        out.features.push(FeatureNode {
            id,
            name: format!("xover_{}_{}", n.name, id),
            feature: n.feature.remap(&ids, fallback),
            provenance,
        });
    }
    repair_dependencies(&mut out);
    Ok(out)
}

/// Rebind dangling selectors to the most recent earlier body. Raw CADFS queries
/// are preserved because rewriting their internal semantics without an evaluator
/// would be unsound.
pub fn repair_dependencies(p: &mut Program) {
    let mut valid = BTreeSet::new();
    let mut last_body = None;
    for n in &mut p.features {
        let fallback = last_body;
        let mut map = BTreeMap::new();
        for dep in n.feature.dependencies() {
            if !valid.contains(&dep) {
                if let Some(body) = fallback { map.insert(dep, body); }
            }
        }
        n.feature = n.feature.remap(&map, fallback);
        valid.insert(n.id);
        if !matches!(n.feature, Feature::Sketch { .. } | Feature::ConstructionPlane { .. } | Feature::ConstructionPoint { .. } | Feature::DeleteBodies { .. }) {
            last_body = Some(n.id);
        }
    }
}

#[cfg(test)]mod tests{use super::*;#[test]fn deterministic_generation(){let a=Generator::new(42,None,GenerationConfig{min_features:10,max_features:10,target_score:0.,..GenerationConfig::default()}).generate("a");let b=Generator::new(42,None,GenerationConfig{min_features:10,max_features:10,target_score:0.,..GenerationConfig::default()}).generate("a");assert_eq!(a.program,b.program);assert!(a.program.validate().is_ok(),"{:?}",a.program.validate());}#[test]fn crossover_is_valid_ir(){let mut g=Generator::new(1,None,GenerationConfig{min_features:8,max_features:8,target_score:0.,..GenerationConfig::default()});let a=g.generate("a").program;let b=Generator::new(2,None,GenerationConfig{min_features:8,max_features:8,target_score:0.,..GenerationConfig::default()}).generate("b").program;let c=crossover(&a,&b,9).unwrap();assert!(c.validate().is_ok(),"{:?}",c.validate());}}
