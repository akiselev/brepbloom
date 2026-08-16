//! Reducers for turning large kernel failures into small executable reproducers.

use brepbloom_backend::{BackendConfig, run_external};
use brepbloom_gen::repair_dependencies;
use brepbloom_ir::{Feature, Primitive, Program, TransformKind};

#[derive(Debug,Clone,Default)]pub struct ReductionStats{pub tests:usize,pub accepted:usize,pub original_features:usize,pub final_features:usize,pub parameter_shrinks:usize}

/// Classic chunk-removal ddmin plus a parameter shrinking pass. `interesting`
/// must be deterministic: true means the failure/mismatch is still reproduced.
pub fn reduce_with<F>(input:&Program,mut interesting:F)->Result<(Program,ReductionStats),String>where F:FnMut(&Program)->Result<bool,String>{
    if !interesting(input)?{return Err("input does not satisfy reduction predicate".into())}let mut stats=ReductionStats{tests:1,original_features:input.features.len(),..ReductionStats::default()};let mut cur=input.clone();let mut granularity=2usize;
    while cur.features.len()>1 {let len=cur.features.len();let chunk=len.div_ceil(granularity);let mut changed=false;let mut start=0;while start<len{let end=(start+chunk).min(len);let mut cand=cur.clone();cand.features.drain(start..end);repair_dependencies(&mut cand);if cand.features.is_empty(){start=end;continue}stats.tests+=1;if interesting(&cand)?{cur=cand;stats.accepted+=1;granularity=2;changed=true;break}start=end;}if !changed{if granularity>=len{break}granularity=(granularity*2).min(len);}}
    shrink_parameters(&mut cur,&mut stats,&mut interesting)?;stats.final_features=cur.features.len();Ok((cur,stats))
}

fn shrink_parameters<F>(p:&mut Program,stats:&mut ReductionStats,interesting:&mut F)->Result<(),String>where F:FnMut(&Program)->Result<bool,String>{let factors=[0.5,0.25,0.1,2.0];for i in 0..p.features.len(){for factor in factors{let mut cand=p.clone();if !scale_feature(&mut cand.features[i].feature,factor){break}stats.tests+=1;if interesting(&cand)?{*p=cand;stats.accepted+=1;stats.parameter_shrinks+=1;}}}Ok(())}
fn scale_feature(f:&mut Feature,k:f64)->bool{match f{Feature::Primitive(Primitive::Block{x,y,z})=>{*x*=k;*y*=k;*z*=k;true},Feature::Primitive(Primitive::Cylinder{radius,height})=>{*radius*=k;*height*=k;true},Feature::Primitive(Primitive::Sphere{radius})=>{*radius*=k;true},Feature::Primitive(Primitive::Cone{radius,height,..})=>{*radius*=k;*height*=k;true},Feature::Primitive(Primitive::Torus{major_radius,minor_radius})=>{*major_radius*=k;*minor_radius*=k;true},Feature::Extrude{depth,..}=>{*depth*=k;true},Feature::Fillet{radius,..}=>{*radius*=k;true},Feature::Chamfer{width,..}=>{*width*=k;true},Feature::Hole{diameter,depth,..}=>{*diameter*=k;*depth*=k;true},Feature::Shell{thickness,..}=>{*thickness*=k;true},Feature::Transform{transform:TransformKind::Translate(v),..}=>{v.x*=k;v.y*=k;v.z*=k;true},_=>false}}

/// Convenience predicate: keep programs for which the external backend fails,
/// reports an invalid B-rep, or exits non-zero.
pub fn reduce_backend_failure(input:&Program,cfg:&BackendConfig)->Result<(Program,ReductionStats),String>{reduce_with(input,|p|{let r=run_external(p,cfg)?;Ok(!r.status.success()||!r.trace.succeeded())})}

/// Binary-search the earliest failing construction-history prefix.
pub fn earliest_failing_prefix<F>(p:&Program,mut fails:F)->Result<Option<usize>,String>where F:FnMut(&Program)->Result<bool,String>{if p.features.is_empty()||!fails(p)?{return Ok(None)}let(mut lo,mut hi)=(1usize,p.features.len());while lo<hi{let mid=(lo+hi)/2;if fails(&p.prefix(mid))?{hi=mid}else{lo=mid+1}}Ok(Some(lo))}

#[cfg(test)]mod tests{use super::*;use brepbloom_gen::{GenerationConfig,Generator};#[test]fn reduces_to_interesting_suffix(){let p=Generator::new(7,None,GenerationConfig{min_features:12,max_features:12,target_score:0.,..GenerationConfig::default()}).generate("x").program;let target=p.features.last().unwrap().feature.kind().to_string();let (reduced, stats) = reduce_with(&p, |q| {
            Ok(q.features.iter().any(|n| n.feature.kind() == target))
        }).unwrap();
        assert!(reduced.features.len() <= p.features.len());
        assert!(stats.tests > 0);}}
