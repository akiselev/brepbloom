//! External backend execution protocol.
//!
//! Backends intentionally run out-of-process. Parasolid sessions are singleton,
//! proprietary-kernel crashes must not take down corpus workers, and the same
//! protocol can drive CADabra/OpenCascade/Onshape reference executors.

use brepbloom_ir::{FeatureId, Program, Vec3};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus { Success, Failed, Unsupported, Skipped }
impl StepStatus { fn as_str(self)->&'static str{match self{Self::Success=>"success",Self::Failed=>"failed",Self::Unsupported=>"unsupported",Self::Skipped=>"skipped"}} fn parse(s:&str)->Result<Self,String>{match s{"success"=>Ok(Self::Success),"failed"=>Ok(Self::Failed),"unsupported"=>Ok(Self::Unsupported),"skipped"=>Ok(Self::Skipped),_=>Err(format!("bad status {s}"))}} }

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub step: usize,
    pub feature_id: FeatureId,
    pub feature_kind: String,
    pub status: StepStatus,
    pub valid: bool,
    pub bodies: usize,
    pub regions: usize,
    pub shells: usize,
    pub faces: usize,
    pub edges: usize,
    pub vertices: usize,
    pub volume: Option<f64>,
    pub area: Option<f64>,
    pub bbox_min: Option<Vec3>,
    pub bbox_max: Option<Vec3>,
    pub artifact: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Trace {
    pub backend: String,
    pub backend_version: String,
    pub program_name: String,
    pub snapshots: Vec<Snapshot>,
    pub metadata: Vec<(String,String)>,
}

impl Trace {
    #[must_use] pub fn succeeded(&self)->bool{!self.snapshots.is_empty()&&self.snapshots.iter().all(|s|s.status==StepStatus::Success&&s.valid)}
    #[must_use] pub fn first_failure(&self)->Option<&Snapshot>{self.snapshots.iter().find(|s|s.status!=StepStatus::Success||!s.valid)}
    #[must_use] pub fn final_snapshot(&self)->Option<&Snapshot>{self.snapshots.last()}
    #[must_use] pub fn encode(&self)->String{
        let mut o=String::from("BBTRACE/1\n");o.push_str(&format!("HEADER\tbackend={}\tversion={}\tprogram={}\n",esc(&self.backend),esc(&self.backend_version),esc(&self.program_name)));
        for(k,v)in &self.metadata{o.push_str(&format!("META\t{}={}\n",esc(k),esc(v)));}
        for s in &self.snapshots{o.push_str(&format!("STEP\tstep={}\tid={}\tkind={}\tstatus={}\tvalid={}\tbodies={}\tregions={}\tshells={}\tfaces={}\tedges={}\tvertices={}\tvolume={}\tarea={}\tbbox_min={}\tbbox_max={}\tartifact={}\tmessage={}\n",s.step,s.feature_id,esc(&s.feature_kind),s.status.as_str(),s.valid,s.bodies,s.regions,s.shells,s.faces,s.edges,s.vertices,opt_f(s.volume),opt_f(s.area),opt_v(s.bbox_min),opt_v(s.bbox_max),esc(s.artifact.as_deref().unwrap_or("")),esc(&s.message)));}o
    }
    pub fn decode(text:&str)->Result<Self,String>{let mut lines=text.lines();if lines.next()!=Some("BBTRACE/1"){return Err("missing BBTRACE/1".into())}let mut t=Self::default();for line in lines{if let Some(rest)=line.strip_prefix("HEADER\t"){let m=fields(rest)?;t.backend=unesc(req(&m,"backend")?)?;t.backend_version=unesc(req(&m,"version")?)?;t.program_name=unesc(req(&m,"program")?)?;}else if let Some(rest)=line.strip_prefix("META\t"){let(k,v)=rest.split_once('=').ok_or("bad META")?;t.metadata.push((unesc(k)?,unesc(v)?));}else if let Some(rest)=line.strip_prefix("STEP\t"){let m=fields(rest)?;let artifact=unesc(req(&m,"artifact")?)?;t.snapshots.push(Snapshot{step:num(&m,"step")?,feature_id:num(&m,"id")?,feature_kind:unesc(req(&m,"kind")?)?,status:StepStatus::parse(req(&m,"status")?)?,valid:boolv(&m,"valid")?,bodies:num(&m,"bodies")?,regions:num(&m,"regions")?,shells:num(&m,"shells")?,faces:num(&m,"faces")?,edges:num(&m,"edges")?,vertices:num(&m,"vertices")?,volume:parse_opt_f(req(&m,"volume")?)?,area:parse_opt_f(req(&m,"area")?)?,bbox_min:parse_opt_v(req(&m,"bbox_min")?)?,bbox_max:parse_opt_v(req(&m,"bbox_max")?)?,artifact:(!artifact.is_empty()).then_some(artifact),message:unesc(req(&m,"message")?)?});}else if !line.trim().is_empty(){return Err(format!("unknown trace line {line}"));}}Ok(t)}
    pub fn write(&self,path:impl AsRef<Path>)->Result<(),String>{fs::write(path,self.encode()).map_err(|e|e.to_string())}
    pub fn read(path:impl AsRef<Path>)->Result<Self,String>{Self::decode(&fs::read_to_string(path).map_err(|e|e.to_string())?)}
}

#[derive(Debug, Clone)]
pub struct BackendConfig {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub export_dir: Option<PathBuf>,
    pub keep_temporary: bool,
}
impl BackendConfig { #[must_use] pub fn new(executable:impl Into<PathBuf>)->Self{Self{executable:executable.into(),args:Vec::new(),export_dir:None,keep_temporary:false}} }

#[derive(Debug)]
pub struct BackendRun { pub trace:Trace, pub status:ExitStatus, pub stdout:String, pub stderr:String }

pub fn run_external(program:&Program,cfg:&BackendConfig)->Result<BackendRun,String>{
    let base=temp_base("brepbloom");fs::create_dir_all(&base).map_err(|e|e.to_string())?;let input=base.join("input.bbp");let trace=base.join("trace.bbtrace");program.write(&input)?;
    let mut c=Command::new(&cfg.executable);c.args(&cfg.args).arg("--input").arg(&input).arg("--trace").arg(&trace);if let Some(d)=&cfg.export_dir{fs::create_dir_all(d).map_err(|e|e.to_string())?;c.arg("--export-dir").arg(d);}let out=c.output().map_err(|e|format!("launch {}: {e}",cfg.executable.display()))?;
    let stdout=String::from_utf8_lossy(&out.stdout).into_owned();let stderr=String::from_utf8_lossy(&out.stderr).into_owned();let parsed=Trace::read(&trace).map_err(|e|format!("backend did not produce a readable trace ({e}); stderr: {stderr}"))?;if !cfg.keep_temporary{let _=fs::remove_dir_all(&base);}Ok(BackendRun{trace:parsed,status:out.status,stdout,stderr})
}

fn temp_base(prefix:&str)->PathBuf{let ns=SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();std::env::temp_dir().join(format!("{prefix}-{}-{ns}",std::process::id()))}

/// Deterministic protocol mock. It validates orchestration/reduction code only;
/// it must never be treated as geometric evidence.
#[must_use]
pub fn mock_trace(program:&Program)->Trace{
    let mut t=Trace{backend:"mock".into(),backend_version:"1".into(),program_name:program.name.clone(),metadata:vec![("warning".into(),"not geometric truth".into())],snapshots:Vec::new()};let mut faces=0usize;let mut edges=0usize;let mut vertices=0usize;
    for(i,n)in program.features.iter().enumerate(){match n.feature.kind(){"primitive"|"extrude"|"revolve"|"sweep"|"loft"=>{faces+=6;edges+=12;vertices+=8},"boolean"=>{faces+=3;edges+=6;vertices+=2},"fillet"|"chamfer"=>{faces+=4;edges+=8},"hole"=>{faces+=3;edges+=4},"circular_pattern"=>{faces=faces.saturating_mul(2);edges=edges.saturating_mul(2);vertices=vertices.saturating_mul(2)},_=>{}}
        t.snapshots.push(Snapshot{step:i,feature_id:n.id,feature_kind:n.feature.kind().into(),status:StepStatus::Success,valid:true,bodies:1,regions:2,shells:1,faces,edges,vertices,volume:Some((faces.max(1)as f64)*10.0),area:Some((edges.max(1)as f64)*2.0),bbox_min:Some(Vec3::new(-10.,-10.,-10.)),bbox_max:Some(Vec3::new(10.,10.,10.)),artifact:None,message:String::new()});
    }t
}

fn esc(s:&str)->String{s.replace('%',"%25").replace('\t',"%09").replace('\n',"%0A").replace('=',"%3D")}
fn unesc(s:&str)->Result<String,String>{let b=s.as_bytes();let mut o=Vec::new();let mut i=0;while i<b.len(){if b[i]==b'%'&&i+2<b.len(){o.push(u8::from_str_radix(&s[i+1..i+3],16).map_err(|_|"bad escape")?);i+=3}else{o.push(b[i]);i+=1}}String::from_utf8(o).map_err(|e|e.to_string())}
fn fields(s:&str)->Result<std::collections::BTreeMap<String,String>,String>{let mut m=std::collections::BTreeMap::new();for x in s.split('\t'){let(k,v)=x.split_once('=').ok_or_else(||format!("bad field {x}"))?;m.insert(k.into(),v.into());}Ok(m)}
fn req<'a>(m:&'a std::collections::BTreeMap<String,String>,k:&str)->Result<&'a str,String>{m.get(k).map(String::as_str).ok_or_else(||format!("missing {k}"))}
fn num<T:std::str::FromStr>(m:&std::collections::BTreeMap<String,String>,k:&str)->Result<T,String>{req(m,k)?.parse().map_err(|_|format!("bad {k}"))}
fn boolv(m:&std::collections::BTreeMap<String,String>,k:&str)->Result<bool,String>{match req(m,k)?{"true"=>Ok(true),"false"=>Ok(false),x=>Err(format!("bad bool {x}"))}}
fn opt_f(x:Option<f64>)->String{x.map_or_else(||"-".into(),|v|v.to_string())} fn parse_opt_f(s:&str)->Result<Option<f64>,String>{if s=="-"{Ok(None)}else{Ok(Some(s.parse().map_err(|_|"bad float")?))}}
fn opt_v(x:Option<Vec3>)->String{x.map_or_else(||"-".into(),|v|format!("{},{},{}",v.x,v.y,v.z))} fn parse_opt_v(s:&str)->Result<Option<Vec3>,String>{if s=="-"{return Ok(None)}let p:Vec<_>=s.split(',').collect();if p.len()!=3{return Err("bad vec".into())}Ok(Some(Vec3::new(p[0].parse().map_err(|_|"bad vec")?,p[1].parse().map_err(|_|"bad vec")?,p[2].parse().map_err(|_|"bad vec")?)))}

#[cfg(test)]mod tests{use super::*;use brepbloom_ir::{Feature,FeatureNode,Primitive};use std::collections::BTreeMap;#[test]fn trace_roundtrip(){let p=Program{name:"x".into(),features:vec![FeatureNode{id:1,name:"a".into(),feature:Feature::Primitive(Primitive::Block{x:1.,y:2.,z:3.}),provenance:BTreeMap::new()}],..Program::default()};let t=mock_trace(&p);assert_eq!(Trace::decode(&t.encode()).unwrap(),t);}}
