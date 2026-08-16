//! Mine empirical CAD construction grammar from imported programs.

use brepbloom_ir::{Feature, Primitive, Program, TransformKind};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Moments {
    pub n: u64,
    pub mean: f64,
    pub m2: f64,
    pub min: f64,
    pub max: f64,
}

impl Moments {
    pub fn observe(&mut self, x: f64) {
        if !x.is_finite() { return; }
        if self.n == 0 { self.min = x; self.max = x; } else { self.min = self.min.min(x); self.max = self.max.max(x); }
        self.n += 1;
        let delta = x - self.mean; self.mean += delta / self.n as f64; self.m2 += delta * (x - self.mean);
    }
    #[must_use] pub fn variance(self) -> f64 { if self.n > 1 { self.m2 / (self.n - 1) as f64 } else { 0.0 } }
    #[must_use] pub fn stddev(self) -> f64 { self.variance().sqrt() }
}

#[derive(Debug, Clone, Default)]
pub struct CorpusModel {
    pub programs: u64,
    pub features: u64,
    pub op_counts: BTreeMap<String, u64>,
    pub transitions: BTreeMap<(String, String), u64>,
    pub motifs: BTreeMap<Vec<String>, u64>,
    pub params: BTreeMap<(String, String), Moments>,
    pub lengths: Moments,
}

impl CorpusModel {
    pub fn observe_program(&mut self, p: &Program) {
        self.programs += 1; self.features += p.features.len() as u64; self.lengths.observe(p.features.len() as f64);
        let kinds: Vec<String> = p.features.iter().map(|n| n.feature.kind().to_string()).collect();
        for k in &kinds { *self.op_counts.entry(k.clone()).or_default() += 1; }
        for w in kinds.windows(2) { *self.transitions.entry((w[0].clone(), w[1].clone())).or_default() += 1; }
        for n in 2..=5 { for w in kinds.windows(n) { *self.motifs.entry(w.to_vec()).or_default() += 1; } }
        for n in &p.features { observe_feature_params(&mut self.params, &n.feature); }
    }

    #[must_use]
    pub fn next_counts(&self, prev: &str) -> Vec<(String,u64)> {
        self.transitions.iter().filter_map(|((a,b),&n)|(a==prev).then(||(b.clone(),n))).collect()
    }

    /// Empirical next-operation counts conditioned on the longest available
    /// suffix of construction history. Motifs (up to length five) take priority
    /// over the first-order transition table; this gives the non-ML generator a
    /// small but useful variable-order Markov grammar.
    #[must_use]
    pub fn next_counts_for_history(&self, history: &[&str]) -> Vec<(String, u64)> {
        let max_context = history.len().min(4);
        for context_len in (1..=max_context).rev() {
            let suffix = &history[history.len() - context_len..];
            let mut counts: BTreeMap<String, u64> = BTreeMap::new();
            for (motif, &n) in &self.motifs {
                if motif.len() != context_len + 1 { continue; }
                if motif[..context_len].iter().map(String::as_str).eq(suffix.iter().copied()) {
                    *counts.entry(motif[context_len].clone()).or_default() += n;
                }
            }
            if !counts.is_empty() { return counts.into_iter().collect(); }
        }
        history.last().map_or_else(Vec::new, |prev| self.next_counts(prev))
    }

    #[must_use]
    pub fn top_motifs(&self, n: usize) -> Vec<(Vec<String>,u64)> {
        let mut x:Vec<_>=self.motifs.iter().map(|(k,&v)|(k.clone(),v)).collect();x.sort_by(|a,b|b.1.cmp(&a.1).then_with(||a.0.cmp(&b.0)));x.truncate(n);x
    }

    #[must_use]
    pub fn param(&self, op:&str,name:&str)->Option<Moments>{self.params.get(&(op.to_string(),name.to_string())).copied()}

    #[must_use]
    pub fn encode(&self)->String{
        let mut o=String::from("BBCORPUS/1\n");o.push_str(&format!("SUMMARY\tprograms={}\tfeatures={}\tlength_n={}\tlength_mean={}\tlength_m2={}\tlength_min={}\tlength_max={}\n",self.programs,self.features,self.lengths.n,self.lengths.mean,self.lengths.m2,self.lengths.min,self.lengths.max));
        for(k,v)in &self.op_counts{o.push_str(&format!("OP\t{}\t{}\n",esc(k),v));}
        for((a,b),v)in &self.transitions{o.push_str(&format!("TRANS\t{}\t{}\t{}\n",esc(a),esc(b),v));}
        for(k,v)in &self.motifs{o.push_str(&format!("MOTIF\t{}\t{}\n",k.iter().map(|x|esc(x)).collect::<Vec<_>>().join("|"),v));}
        for((op,n),m)in &self.params{o.push_str(&format!("PARAM\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",esc(op),esc(n),m.n,m.mean,m.m2,m.min,m.max));}
        o
    }
    pub fn decode(s:&str)->Result<Self,String>{
        let mut lines=s.lines();if lines.next()!=Some("BBCORPUS/1"){return Err("missing BBCORPUS/1".into())}let mut m=Self::default();
        for line in lines{let p:Vec<_>=line.split('\t').collect();if p.is_empty(){continue}match p[0]{
            "SUMMARY"=>{let fields=parse_eq(&p[1..]);m.programs=num(&fields,"programs")?;m.features=num(&fields,"features")?;m.lengths=Moments{n:num(&fields,"length_n")?,mean:fnum(&fields,"length_mean")?,m2:fnum(&fields,"length_m2")?,min:fnum(&fields,"length_min")?,max:fnum(&fields,"length_max")?};},
            "OP" if p.len()==3=>{m.op_counts.insert(unesc(p[1])?,p[2].parse().map_err(|_|"bad op count")?);},
            "TRANS" if p.len()==4=>{m.transitions.insert((unesc(p[1])?,unesc(p[2])?),p[3].parse().map_err(|_|"bad trans count")?);},
            "MOTIF" if p.len()==3=>{let k=if p[1].is_empty(){Vec::new()}else{p[1].split('|').map(unesc).collect::<Result<Vec<_>,_>>()?};m.motifs.insert(k,p[2].parse().map_err(|_|"bad motif count")?);},
            "PARAM" if p.len()==8=>{m.params.insert((unesc(p[1])?,unesc(p[2])?),Moments{n:p[3].parse().map_err(|_|"bad param")?,mean:p[4].parse().map_err(|_|"bad param")?,m2:p[5].parse().map_err(|_|"bad param")?,min:p[6].parse().map_err(|_|"bad param")?,max:p[7].parse().map_err(|_|"bad param")?});},
            _=>return Err(format!("bad corpus line {line}")),
        }}Ok(m)
    }
    pub fn write(&self,path:impl AsRef<Path>)->Result<(),String>{fs::write(path,self.encode()).map_err(|e|e.to_string())}
    pub fn read(path:impl AsRef<Path>)->Result<Self,String>{Self::decode(&fs::read_to_string(path).map_err(|e|e.to_string())?)}
}

fn observe_feature_params(p:&mut BTreeMap<(String,String),Moments>,f:&Feature){let op=f.kind().to_string();let mut x=|name:&str,v:f64|p.entry((op.clone(),name.into())).or_default().observe(v);match f{
 Feature::Primitive(Primitive::Block{x:a,y:b,z:c})=>{x("x",*a);x("y",*b);x("z",*c)},Feature::Primitive(Primitive::Cylinder{radius,height})=>{x("radius",*radius);x("height",*height)},Feature::Primitive(Primitive::Sphere{radius})=>x("radius",*radius),Feature::Primitive(Primitive::Cone{radius,height,semi_angle})=>{x("radius",*radius);x("height",*height);x("semi_angle",*semi_angle)},Feature::Primitive(Primitive::Torus{major_radius,minor_radius})=>{x("major_radius",*major_radius);x("minor_radius",*minor_radius)},
 Feature::Extrude{depth,draft_angle,..}=>{x("depth",*depth);if let Some(v)=draft_angle{x("draft_angle",*v)}},Feature::Revolve{angle,..}=>x("angle",*angle),Feature::Fillet{radius,..}=>x("radius",*radius),Feature::Chamfer{width,second_width,angle,..}=>{x("width",*width);if let Some(v)=second_width{x("second_width",*v)}if let Some(v)=angle{x("angle",*v)}},Feature::Hole{diameter,depth,..}=>{x("diameter",*diameter);x("depth",*depth)},Feature::Shell{thickness,..}=>x("thickness",*thickness),Feature::CircularPattern{count,angle,..}=>{x("count",*count as f64);x("angle",*angle)},Feature::Transform{transform:TransformKind::UniformScale{factor,..},..}=>x("scale",*factor),_=>{}
}}
fn esc(s:&str)->String{s.replace('%',"%25").replace('\t',"%09").replace('|',"%7C")}
fn unesc(s:&str)->Result<String,String>{let mut o=String::new();let b=s.as_bytes();let mut i=0;while i<b.len(){if b[i]==b'%'&&i+2<b.len(){let h=&s[i+1..i+3];let v=u8::from_str_radix(h,16).map_err(|_|"bad escape")?;o.push(v as char);i+=3}else{o.push(b[i] as char);i+=1}}Ok(o)}
fn parse_eq(p:&[&str])->BTreeMap<String,String>{p.iter().filter_map(|x|x.split_once('=')).map(|(a,b)|(a.into(),b.into())).collect()}
fn num<T:std::str::FromStr>(m:&BTreeMap<String,String>,k:&str)->Result<T,String>{m.get(k).ok_or_else(||format!("missing {k}"))?.parse().map_err(|_|format!("bad {k}"))}
fn fnum(m:&BTreeMap<String,String>,k:&str)->Result<f64,String>{num(m,k)}

#[cfg(test)]mod tests{use super::*;use brepbloom_ir::{FeatureNode,Primitive};#[test]fn mining(){let p=Program{name:"x".into(),features:vec![FeatureNode{id:1,name:"a".into(),feature:Feature::Primitive(Primitive::Block{x:1.,y:2.,z:3.}),provenance:BTreeMap::new()},FeatureNode{id:2,name:"b".into(),feature:Feature::Fillet{edges:brepbloom_ir::Selector::AllEdges(1),radius:.2},provenance:BTreeMap::new()}],..Program::default()};let mut m=CorpusModel::default();m.observe_program(&p);assert_eq!(m.transitions.get(&("primitive".into(),"fillet".into())),Some(&1));assert_eq!(CorpusModel::decode(&m.encode()).unwrap().programs,1);}}
