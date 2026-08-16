//! Training-record export for autoregressive CAD policies.
//!
//! Each record contains the state *before* one feature, a compact history, and
//! the exact serialized feature record to predict. JSONL is written manually so
//! the core workspace remains dependency-free.

use brepbloom_backend::{Snapshot, Trace};
use brepbloom_ir::Program;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct ExportStats {
    pub programs: usize,
    pub records: usize,
    pub skipped_failed_steps: usize,
}

pub fn append_trajectory(program: &Program, trace: &Trace, output: impl AsRef<Path>, include_failures: bool) -> Result<ExportStats, String> {
    let mut file = OpenOptions::new().create(true).append(true).open(output).map_err(|e|e.to_string())?;
    let mut stats = ExportStats { programs: 1, ..ExportStats::default() };
    let mut history: Vec<&str> = Vec::new();
    for (i, node) in program.features.iter().enumerate() {
        let outcome = trace.snapshots.get(i);
        if outcome.is_some_and(|s| !s.valid || s.status != brepbloom_backend::StepStatus::Success) && !include_failures {
            stats.skipped_failed_steps += 1;
            break;
        }
        let before = if i == 0 { None } else { trace.snapshots.get(i-1) };
        let action_line = program.prefix(i+1).encode().lines().last().unwrap_or_default().to_string();
        let record = record_json(program, i, &history, before, outcome, &action_line);
        writeln!(file, "{record}").map_err(|e|e.to_string())?;
        stats.records += 1;
        history.push(node.feature.kind());
    }
    Ok(stats)
}

pub fn write_manifest(path: impl AsRef<Path>, stats: &ExportStats, source: &str) -> Result<(), String> {
    let text=format!("format=brepbloom-trajectory-jsonl-v1\nsource={}\nprograms={}\nrecords={}\nskipped_failed_steps={}\n",source,stats.programs,stats.records,stats.skipped_failed_steps);
    fs::write(path,text).map_err(|e|e.to_string())
}

fn record_json(program:&Program,step:usize,history:&[&str],before:Option<&Snapshot>,outcome:Option<&Snapshot>,action:&str)->String{
    let node=&program.features[step];
    format!(
        "{{\"schema\":1,\"program\":{},\"source\":{},\"step\":{},\"feature_id\":{},\"history\":[{}],\"state\":{},\"action_kind\":{},\"action_bbp\":{},\"outcome\":{}}}",
        js(&program.name),
        js(program.source.as_deref().unwrap_or("")),
        step,
        node.id,
        history.iter().map(|x|js(x)).collect::<Vec<_>>().join(","),
        snapshot_json(before),
        js(node.feature.kind()),
        js(action),
        snapshot_json(outcome),
    )
}

fn snapshot_json(s:Option<&Snapshot>)->String{
    let Some(s)=s else{return "null".into()};
    format!("{{\"valid\":{},\"bodies\":{},\"regions\":{},\"shells\":{},\"faces\":{},\"edges\":{},\"vertices\":{},\"volume\":{},\"area\":{},\"bbox_min\":{},\"bbox_max\":{}}}",s.valid,s.bodies,s.regions,s.shells,s.faces,s.edges,s.vertices,opt_num(s.volume),opt_num(s.area),vec_json(s.bbox_min),vec_json(s.bbox_max))
}
fn opt_num(x:Option<f64>)->String{x.filter(|v|v.is_finite()).map_or_else(||"null".into(),|v|v.to_string())}
fn vec_json(x:Option<brepbloom_ir::Vec3>)->String{x.filter(|v|v.is_finite()).map_or_else(||"null".into(),|v|format!("[{},{},{}]",v.x,v.y,v.z))}
fn js(s:&str)->String{let mut o=String::from("\"");for c in s.chars(){match c{'\"'=>o.push_str("\\\""),'\\'=>o.push_str("\\\\"),'\n'=>o.push_str("\\n"),'\r'=>o.push_str("\\r"),'\t'=>o.push_str("\\t"),c if c<' '=>o.push_str(&format!("\\u{:04x}",c as u32)),c=>o.push(c)}}o.push('\"');o}

#[cfg(test)]
mod tests {
    use super::*;
    use brepbloom_backend::mock_trace;
    use brepbloom_ir::{Feature,FeatureNode,Primitive};
    use std::collections::BTreeMap;
    #[test]
    fn record_contains_action() {
        let p=Program{name:"x".into(),features:vec![FeatureNode{id:1,name:"base".into(),feature:Feature::Primitive(Primitive::Block{x:1.,y:2.,z:3.}),provenance:BTreeMap::new()}],..Program::default()};
        let t=mock_trace(&p);let r=record_json(&p,0,&[],None,t.snapshots.first(),p.encode().lines().last().unwrap());assert!(r.contains("action_kind"));assert!(r.contains("primitive"));
    }
}
