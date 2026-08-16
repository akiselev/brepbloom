//! Turn an existing Parasolid transmit file into a BrepBloom trace so reference
//! B-reps (for example ABC models) can use the same differential comparator.

use brepbloom_backend::{Snapshot, StepStatus, Trace};
use brepbloom_ir::Vec3 as IrVec3;
use parasolid::{Body, FrustrumConfig, Session, SessionConfig};
use std::env;
use std::path::PathBuf;

fn arg(key:&str)->Option<String>{let a:Vec<String>=env::args().skip(1).collect();a.iter().position(|x|x==key).and_then(|i|a.get(i+1)).cloned()}

fn snapshot(bodies:&[Body])->Snapshot{
    let mut s=Snapshot{step:0,feature_id:0,feature_kind:"reference_model".into(),status:StepStatus::Success,valid:true,bodies:bodies.len(),regions:0,shells:0,faces:0,edges:0,vertices:0,volume:Some(0.0),area:Some(0.0),bbox_min:None,bbox_max:None,artifact:None,message:String::new()};
    for b in bodies{
        match b.check(){Ok(f) if !f.is_empty()=>{s.valid=false;s.message=format!("{} Parasolid fault(s)",f.len())},Err(e)=>{s.valid=false;s.message=e.to_string()},_=>{}}
        if let Ok(t)=b.topology_summary(){s.regions+=t.regions;s.shells+=t.shells;s.faces+=t.faces;s.edges+=t.edges;s.vertices+=t.vertices;}
        if let Ok(m)=b.mass_props(){s.volume=Some(s.volume.unwrap_or(0.0)+m.amount);s.area=Some(s.area.unwrap_or(0.0)+m.periphery);}
        if let Ok(bb)=b.bounding_box(){
            s.bbox_min=Some(match s.bbox_min{None=>IrVec3::new(bb.min.x,bb.min.y,bb.min.z),Some(x)=>IrVec3::new(x.x.min(bb.min.x),x.y.min(bb.min.y),x.z.min(bb.min.z))});
            s.bbox_max=Some(match s.bbox_max{None=>IrVec3::new(bb.max.x,bb.max.y,bb.max.z),Some(x)=>IrVec3::new(x.x.max(bb.max.x),x.y.max(bb.max.y),x.z.max(bb.max.z))});
        }
    }
    if bodies.is_empty(){s.valid=false;s.volume=None;s.area=None;s.message="reference file contained no bodies".into();}
    s
}

fn run()->Result<(),String>{
    let base=PathBuf::from(arg("--base-dir").ok_or("--base-dir required")?);
    let key=arg("--key").ok_or("--key required (filename without the .xmt_txt extension)")?;
    let trace_path=PathBuf::from(arg("--trace").ok_or("--trace required")?);
    let session=Session::start(SessionConfig::new().frustrum(FrustrumConfig::new().base_dir(base.clone())).check_arguments(true).general_topology(true)).map_err(|e|e.to_string())?;
    let version=session.kernel_version().map(|v|format!("{}.{}.{}",v.0,v.1,v.2)).unwrap_or_else(|_|"unknown".into());
    let bodies=parasolid::fileio::receive(&key).map_err(|e|e.to_string())?;
    let trace=Trace{backend:"parasolid-reference".into(),backend_version:version,program_name:key.clone(),snapshots:vec![snapshot(&bodies)],metadata:vec![("base_dir".into(),base.display().to_string())]};
    trace.write(trace_path)?;drop(session);Ok(())
}
fn main(){if let Err(e)=run(){eprintln!("brepbloom-parasolid-inspect: {e}");std::process::exit(2)}}
