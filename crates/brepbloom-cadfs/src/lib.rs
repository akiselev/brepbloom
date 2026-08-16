//! Import the cleaned FeatureScript representation distributed by CADFS.
//!
//! This is intentionally a tolerant *corpus importer*, not a complete
//! FeatureScript interpreter.  It recognizes the CADFS operation vocabulary,
//! extracts the semantically important parameters, normalizes units to mm/rad,
//! and preserves anything it cannot yet lower as raw FeatureScript.

use brepbloom_ir::{
    BooleanKind, Feature, FeatureId, FeatureNode, Frame, NewBodyOp, PlaneRef, Program, Selector,
    SketchEntity, TransformKind, Vec2, Vec3,
};
use std::collections::{BTreeMap, BTreeSet};

const OPS: &[&str] = &[
    "newSketch", "skLineSegment", "skCircle", "skArc", "skEllipse", "skSpline", "skPoint", "skSolve",
    "extrude", "revolve", "sweep", "loft", "booleanBodies", "fillet", "chamfer", "hole", "shell",
    "transform", "mirror", "circularPattern", "deleteBodies", "cPlane", "cPoint", "assignVariable",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub offset: usize,
    pub op: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub program: Program,
    pub diagnostics: Vec<Diagnostic>,
    pub operation_counts: BTreeMap<String, usize>,
    pub recognized_calls: usize,
    pub preserved_opaque: usize,
}

#[derive(Debug, Clone)]
struct Call {
    name: String,
    start: usize,
    text: String,
    args: Vec<String>,
}

pub fn import_str(name: &str, source: &str) -> ImportReport {
    let mut report = ImportReport::default();
    report.program.name = name.to_string();
    report.program.source = Some("CADFS FeatureScript".into());
    report.program.metadata.insert("importer".into(), "brepbloom-cadfs".into());

    let calls = scan_calls(source, OPS);
    report.recognized_calls = calls.len();
    let mut source_ids: BTreeMap<String, FeatureId> = BTreeMap::new();
    let mut next_id: FeatureId = 1;
    let mut open_sketch: Option<(FeatureId, String, PlaneRef, Vec<SketchEntity>, usize)> = None;

    for call in calls {
        *report.operation_counts.entry(call.name.clone()).or_default() += 1;
        if call.name == "newSketch" {
            if let Some((id, src_name, plane, entities, offset)) = open_sketch.take() {
                finish_sketch(&mut report, id, src_name, plane, entities, offset);
            }
            let src_name = source_feature_name(call.args.get(1)).unwrap_or_else(|| format!("sketch_{next_id}"));
            let plane = call.args.get(2).and_then(|x| parse_map(x).get("sketchPlane").cloned()).map(|x| parse_plane(&x, &source_ids)).unwrap_or(PlaneRef::XY);
            let id = next_id; next_id += 1; source_ids.insert(src_name.clone(), id);
            open_sketch = Some((id, src_name, plane, Vec::new(), call.start));
            continue;
        }
        if call.name.starts_with("sk") && call.name != "skSolve" {
            if let Some((_, _, _, entities, _)) = &mut open_sketch {
                match parse_sketch_entity(&call) {
                    Ok(e) => entities.push(e),
                    Err(msg) => { entities.push(SketchEntity::RawCadfs(call.text.clone())); report.diagnostics.push(Diagnostic { offset: call.start, op: Some(call.name.clone()), message: msg }); }
                }
            }
            continue;
        }
        if call.name == "skSolve" {
            if let Some((id, src_name, plane, entities, offset)) = open_sketch.take() {
                finish_sketch(&mut report, id, src_name, plane, entities, offset);
            }
            continue;
        }
        if call.name == "assignVariable" { continue; }
        if let Some((id, src_name, plane, entities, offset)) = open_sketch.take() {
            finish_sketch(&mut report, id, src_name, plane, entities, offset);
        }

        let src_name = source_feature_name(call.args.get(1)).unwrap_or_else(|| format!("{}_{}", call.name, next_id));
        let id = next_id; next_id += 1;
        let params = call.args.get(2).map(|x| parse_map(x)).unwrap_or_default();
        let (feature, opaque) = parse_geometric(&call.name, &params, &call.text, &source_ids, id, &mut report.diagnostics, call.start);
        if opaque { report.preserved_opaque += 1; }
        source_ids.insert(src_name.clone(), id);
        report.program.features.push(FeatureNode {
            id,
            name: src_name,
            feature,
            provenance: BTreeMap::from([("cadfs.offset".into(), call.start.to_string()), ("cadfs.raw".into(), call.text)]),
        });
    }
    if let Some((id, src_name, plane, entities, offset)) = open_sketch.take() {
        finish_sketch(&mut report, id, src_name, plane, entities, offset);
    }
    report.program.metadata.insert("recognized_calls".into(), report.recognized_calls.to_string());
    report.program.metadata.insert("opaque_features".into(), report.preserved_opaque.to_string());
    report
}

fn finish_sketch(report: &mut ImportReport, id: FeatureId, name: String, plane: PlaneRef, entities: Vec<SketchEntity>, offset: usize) {
    if entities.is_empty() {
        report.diagnostics.push(Diagnostic { offset, op: Some("newSketch".into()), message: "sketch had no parsed entities; preserving placeholder".into() });
    }
    report.program.features.push(FeatureNode { id, name, feature: Feature::Sketch { plane, entities: if entities.is_empty() { vec![SketchEntity::RawCadfs("empty-sketch".into())] } else { entities } }, provenance: BTreeMap::from([("cadfs.offset".into(), offset.to_string())]) });
}

fn parse_geometric(name: &str, p: &BTreeMap<String,String>, raw: &str, ids: &BTreeMap<String,FeatureId>, id: FeatureId, diags: &mut Vec<Diagnostic>, offset: usize) -> (Feature,bool) {
    let q = |keys: &[&str]| -> Selector { keys.iter().find_map(|k| p.get(*k)).map(|x| parse_selector(x, ids)).unwrap_or(Selector::Empty) };
    let target = || p.get("booleanScope").or_else(||p.get("targets")).map(|x| parse_selector(x, ids));
    let op = parse_new_body_op(p.get("operationType").map(String::as_str));
    let num = |keys:&[&str], default:f64| -> f64 { keys.iter().find_map(|k|p.get(*k)).and_then(|x|parse_quantity(x)).unwrap_or(default) };
    match name {
        "extrude" => {
            let profile=q(&["entities"]); let depth=num(&["depth","endDepth"],10.0); let draft=p.get("draftAngle").and_then(|x|parse_quantity(x));
            let direction=p.get("direction").and_then(|x|parse_vec3(x)).unwrap_or(Vec3::new(0.0,0.0,1.0));
            (Feature::Extrude{profile,direction,depth:depth.abs().max(1e-6),op,target:target(),draft_angle:draft},false)
        }
        "revolve" => {
            let profile=q(&["entities"]); let angle=if p.get("revolveType").is_some_and(|x|x.contains("FULL")){std::f64::consts::TAU}else{num(&["angle"],std::f64::consts::TAU)};
            let axis_dir=p.get("axisDirection").and_then(|x|parse_vec3(x)).unwrap_or(Vec3::new(0.0,0.0,1.0));
            let axis_origin=p.get("axisOrigin").and_then(|x|parse_vec3(x)).unwrap_or(Vec3::default());
            (Feature::Revolve{profile,axis_origin,axis_dir,angle,op,target:target()},false)
        }
        "sweep" => (Feature::Sweep{profile:q(&["profiles","profile"]),path:q(&["path"]),op,target:target()},false),
        "loft" => {
            let profiles=p.get("profileSubqueries").or_else(||p.get("profiles")).map(|x|parse_selector_list(x,ids)).unwrap_or_else(||vec![q(&["profile"])]);
            let guides=p.get("guides").or_else(||p.get("guidesArray")).map(|x|parse_selector_list(x,ids)).unwrap_or_default();
            (Feature::Loft{profiles,guides,make_solid:p.get("makeSolid").map(|x|x.trim()=="true").unwrap_or(true),op,target:target()},false)
        }
        "booleanBodies" => {
            let kind=match p.get("operationType").map(String::as_str){Some(x) if x.contains("SUBTRACTION")||x.contains("SUBTRACT")=>BooleanKind::Subtract,Some(x) if x.contains("INTERSECTION")||x.contains("INTERSECT")=>BooleanKind::Intersect,_=>BooleanKind::Union};
            let t=q(&["targets"]); let tools=p.get("tools").map(|x|parse_selector_list(x,ids)).unwrap_or_default();
            (Feature::Boolean{kind,target:t,tools,keep_tools:p.get("keepTools").is_some_and(|x|x.trim()=="true")},false)
        }
        "fillet" => (Feature::Fillet{edges:q(&["entities"]),radius:num(&["radius"],1.0).abs().max(1e-6)},false),
        "chamfer" => (Feature::Chamfer{edges:q(&["entities"]),width:num(&["width","width1"],1.0).abs().max(1e-6),second_width:p.get("width2").and_then(|x|parse_quantity(x)),angle:p.get("angle").and_then(|x|parse_quantity(x))},false),
        "hole" => {
            let diameter=num(&["holeDiameter","diameter","tapDrillDiameter"],5.0).abs().max(1e-6); let depth=num(&["holeDepth","depth"],10.0).abs().max(1e-6);
            let counterbore=match(p.get("cboreDiameter").or_else(||p.get("cBoreDiameter")),p.get("cboreDepth").or_else(||p.get("cBoreDepth"))){(Some(a),Some(b))=>parse_quantity(a).zip(parse_quantity(b)),_=>None};
            let countersink=match(p.get("csinkDiameter").or_else(||p.get("cSinkDiameter")),p.get("csinkAngle").or_else(||p.get("cSinkAngle"))){(Some(a),Some(b))=>parse_quantity(a).zip(parse_quantity(b)),_=>None};
            (Feature::Hole{targets:q(&["locations","scope"]),points:Vec::new(),direction:Vec3::new(0.0,0.0,-1.0),diameter,depth,counterbore,countersink},false)
        }
        "shell" => (Feature::Shell{bodies:q(&["entities","parts"]),remove_faces:q(&["faces"]),thickness:num(&["thickness"],1.0).abs().max(1e-6)},false),
        "transform" => {
            let entities=q(&["entities"]); let tt=p.get("transformType").map(String::as_str).unwrap_or("");
            let transform=if tt.contains("ROTATION") {TransformKind::Rotate{origin:Vec3::default(),axis:Vec3::new(0.0,0.0,1.0),angle:num(&["angle"],0.0)}} else if tt.contains("SCALE") {TransformKind::UniformScale{center:Vec3::default(),factor:num(&["scale"],1.0)}} else {TransformKind::Translate(Vec3::new(num(&["dx"],0.0),num(&["dy"],0.0),num(&["dz"],0.0)))};
            (Feature::Transform{entities,transform,copy:p.get("makeCopy").is_some_and(|x|x.trim()=="true")},false)
        }
        "mirror" => (Feature::Mirror{entities:q(&["entities"]),origin:Vec3::default(),normal:Vec3::new(1.0,0.0,0.0)},false),
        "circularPattern" => (Feature::CircularPattern{entities:q(&["entities","faces"]),axis_origin:Vec3::default(),axis_dir:Vec3::new(0.0,0.0,1.0),count:num(&["instanceCount"],2.0).round().max(2.0) as u32,angle:num(&["angle"],std::f64::consts::TAU)},false),
        "deleteBodies" => (Feature::DeleteBodies{entities:q(&["entities"])},false),
        "cPlane" => (Feature::ConstructionPlane{frame:Frame::default()},false),
        "cPoint" => (Feature::ConstructionPoint{point:Vec3::default()},false),
        other => { diags.push(Diagnostic{offset,op:Some(other.into()),message:format!("operation preserved opaque at IR feature {id}")}); (Feature::OpaqueCadfs{op:other.into(),raw:raw.into()},true) }
    }
}

fn parse_new_body_op(v: Option<&str>) -> NewBodyOp {
    match v.unwrap_or("") { x if x.contains("ADD") => NewBodyOp::Add, x if x.contains("REMOVE") => NewBodyOp::Remove, x if x.contains("INTERSECT") => NewBodyOp::Intersect, _ => NewBodyOp::New }
}

fn parse_plane(s:&str, ids:&BTreeMap<String,FeatureId>)->PlaneRef {
    if s.contains("Top.planeOp") { PlaneRef::XY } else if s.contains("Front.planeOp") { PlaneRef::ZX } else if s.contains("Right.planeOp") { PlaneRef::YZ } else { let q=parse_selector(s,ids); if matches!(q,Selector::RawCadfs(_)|Selector::Empty){PlaneRef::RawCadfs(s.into())}else{PlaneRef::Face(q)} }
}

fn parse_sketch_entity(call:&Call)->Result<SketchEntity,String> {
    let p=call.args.get(2).map(|x|parse_map(x)).unwrap_or_default();
    let construction=p.get("construction").is_some_and(|x|x.trim()=="true");
    match call.name.as_str() {
        "skLineSegment" => Ok(SketchEntity::Line{a:p.get("start").and_then(|x|parse_vec2(x)).ok_or("line start not parsed")?,b:p.get("end").and_then(|x|parse_vec2(x)).ok_or("line end not parsed")?,construction}),
        "skCircle" => Ok(SketchEntity::Circle{center:p.get("center").and_then(|x|parse_vec2(x)).ok_or("circle center not parsed")?,radius:p.get("radius").and_then(|x|parse_quantity(x)).ok_or("circle radius not parsed")?,construction}),
        "skArc" => Ok(SketchEntity::Arc{center:p.get("center").and_then(|x|parse_vec2(x)).ok_or("arc center not parsed")?,radius:p.get("radius").and_then(|x|parse_quantity(x)).ok_or("arc radius not parsed")?,start_angle:p.get("startAngle").and_then(|x|parse_quantity(x)).unwrap_or(0.0),end_angle:p.get("endAngle").and_then(|x|parse_quantity(x)).unwrap_or(std::f64::consts::PI),construction}),
        "skPoint" => Ok(SketchEntity::Point(p.get("position").and_then(|x|parse_vec2(x)).ok_or("point position not parsed")?)),
        _ => Ok(SketchEntity::RawCadfs(call.text.clone())),
    }
}

fn source_feature_name(arg: Option<&String>) -> Option<String> { source_feature_name_str(arg?) }
fn source_feature_name_str(s: &str) -> Option<String> { let mut last=None; let b=s.as_bytes(); let mut i=0;
    while i<b.len(){ if b[i]==b'"'{let start=i+1;i=start;while i<b.len()&&b[i]!=b'"'{i+=1}if i<b.len(){last=Some(s[start..i].to_string())}} i+=1; }
    last
}

fn scan_calls(source:&str,names:&[&str])->Vec<Call>{
    let wanted:BTreeSet<&str>=names.iter().copied().collect(); let bytes=source.as_bytes(); let mut out=Vec::new(); let mut i=0;
    while i<bytes.len(){
        if is_ident_start(bytes[i]) { let start=i; i+=1; while i<bytes.len()&&is_ident(bytes[i]){i+=1} let name=&source[start..i]; let mut j=i; while j<bytes.len()&&bytes[j].is_ascii_whitespace(){j+=1} if j<bytes.len()&&bytes[j]==b'('&&wanted.contains(name){ if let Some(end)=balanced_end(source,j,b'(',b')'){let text=source[start..=end].to_string();let inner=&source[j+1..end];out.push(Call{name:name.into(),start,text,args:split_top_level(inner,',')});i=end+1;continue;} } } else { i+=1; }
    }
    out.sort_by_key(|c|c.start);out
}

fn balanced_end(s:&str,start:usize,open:u8,close:u8)->Option<usize>{let b=s.as_bytes();let mut depth=0i32;let mut quote=None;let mut esc=false;for(i,&ch)in b.iter().enumerate().skip(start){if let Some(q)=quote{if esc{esc=false;continue}if ch==b'\\'{esc=true}else if ch==q{quote=None}continue}if ch==b'"'||ch==b'\''{quote=Some(ch);continue}if ch==open{depth+=1}else if ch==close{depth-=1;if depth==0{return Some(i)}}}None}
fn split_top_level(s:&str,sep:char)->Vec<String>{let mut out=Vec::new();let mut start=0;let mut dp=0i32;let mut db=0i32;let mut ds=0i32;let mut quote=None;let mut esc=false;for(i,ch)in s.char_indices(){if let Some(q)=quote{if esc{esc=false;continue}if ch=='\\'{esc=true}else if ch==q{quote=None}continue}match ch{'"'|'\''=>quote=Some(ch),'('=>dp+=1,')'=>dp-=1,'{'=>db+=1,'}'=>db-=1,'['=>ds+=1,']'=>ds-=1,_=>{}}if ch==sep&&dp==0&&db==0&&ds==0{out.push(s[start..i].trim().to_string());start=i+ch.len_utf8();}}out.push(s[start..].trim().to_string());out}
fn parse_map(s:&str)->BTreeMap<String,String>{let t=s.trim();let inner=if t.starts_with('{')&&t.ends_with('}') {&t[1..t.len()-1]}else{return BTreeMap::new()};let mut m=BTreeMap::new();for item in split_top_level(inner,','){if let Some((k,v))=split_map_item(&item){m.insert(k,v);}}m}
fn split_map_item(s:&str)->Option<(String,String)>{let parts=split_top_level(s,':');if parts.len()<2{return None}let k=parts[0].trim().trim_matches('"').to_string();Some((k,parts[1..].join(":").trim().to_string()))}
fn is_ident_start(b:u8)->bool{b.is_ascii_alphabetic()||b==b'_'} fn is_ident(b:u8)->bool{b.is_ascii_alphanumeric()||b==b'_'}

/// Normalize a FeatureScript scalar to millimetres for lengths and radians for angles.
#[must_use]
pub fn parse_quantity(s:&str)->Option<f64>{
    let t=s.trim().replace('('," ").replace(')'," "); let first=t.split(|c:char|!(c.is_ascii_digit()||c=='.'||c=='-'||c=='+'||c=='e'||c=='E')).find(|x|!x.is_empty())?; let mut v=first.parse::<f64>().ok()?;
    let l=t.to_ascii_lowercase(); if l.contains("inch")||l.contains(" in") {v*=25.4}else if l.contains("centimeter")||l.contains(" cm") {v*=10.0}else if (l.contains("meter")||l.contains(" m"))&&!l.contains("millimeter") {v*=1000.0}else if l.contains("degree")||l.contains(" deg") {v=v.to_radians()}
    Some(v)
}

fn parse_vec2(s:&str)->Option<Vec2>{let inner=call_inner(s,"vector").or_else(||call_inner(s,"v"))?;let p=split_top_level(inner,',');if p.len()<2{return None}Some(Vec2::new(parse_quantity(&p[0])?,parse_quantity(&p[1])?))}
fn parse_vec3(s:&str)->Option<Vec3>{let inner=call_inner(s,"vector")?;let p=split_top_level(inner,',');if p.len()<3{return None}Some(Vec3::new(parse_quantity(&p[0])?,parse_quantity(&p[1])?,parse_quantity(&p[2])?))}
fn call_inner<'a>(s:&'a str,name:&str)->Option<&'a str>{let pos=s.find(name)?;let op=s[pos+name.len()..].find('(')?+pos+name.len();let end=balanced_end(s,op,b'(',b')')?;Some(&s[op+1..end])}

fn parse_selector(s:&str,ids:&BTreeMap<String,FeatureId>)->Selector{
    let t=s.trim();
    if t.contains("qUnion") { if let Some(lb)=t.find('['){if let Some(rb)=matching_square(t,lb){let xs=split_top_level(&t[lb+1..rb],',').into_iter().map(|x|parse_selector(&x,ids)).collect();return Selector::Union(xs);}} }
    if t.contains("qCreatedBy") { if let Some(name)=source_feature_name_str(t) { if let Some(&id)=ids.get(&name){let kind=if t.contains("EntityType.EDGE")||t.contains(", EDGE") {brepbloom_ir::EntityKind::Edge}else if t.contains("EntityType.FACE")||t.contains(", FACE") {brepbloom_ir::EntityKind::Face}else if t.contains("EntityType.VERTEX") {brepbloom_ir::EntityKind::Vertex}else{brepbloom_ir::EntityKind::Body};return Selector::CreatedBy{feature:id,kind};} } }
    if let Some(name)=ids.keys().find(|k|t.contains(k.as_str())) { return Selector::Body(ids[name]); }
    if t=="qUnion([])"||t=="[]" {Selector::Empty}else{Selector::RawCadfs(t.to_string())}
}
fn parse_selector_list(s:&str,ids:&BTreeMap<String,FeatureId>)->Vec<Selector>{match parse_selector(s,ids){Selector::Union(xs)=>xs,x=>vec![x]}}
fn matching_square(s:&str,start:usize)->Option<usize>{balanced_end(s,start,b'[',b']')}

#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn quantities(){assert!((parse_quantity("2 * inch").unwrap()-50.8).abs()<1e-9);assert!((parse_quantity("90 * degree").unwrap()-std::f64::consts::FRAC_PI_2).abs()<1e-9);}
 #[test] fn imports_basic_cadfs(){let src=r#"FeatureScript 2500;
 var sk = newSketch(context, id + "F0", { "sketchPlane" : qCreatedBy(makeId("Top.planeOp"), EntityType.FACE) });
 skLineSegment(sk, "E0", { "start" : vector(0,0) * millimeter, "end" : vector(10,0) * millimeter });
 skLineSegment(sk, "E1", { "start" : vector(10,0) * millimeter, "end" : vector(10,10) * millimeter });
 skSolve(sk);
 extrude(context, id + "F1", { "entities" : qCreatedBy(id + "F0", EntityType.FACE), "depth" : 5 * millimeter });
 fillet(context, id + "F2", { "entities" : qCreatedBy(id + "F1", EntityType.EDGE), "radius" : 1 * millimeter });
 "#;let r=import_str("x",src);assert_eq!(r.program.features.len(),3);assert!(matches!(r.program.features[1].feature,Feature::Extrude{..}));assert!(r.program.validate().is_ok(),"{:?}",r.program.validate());}
}
