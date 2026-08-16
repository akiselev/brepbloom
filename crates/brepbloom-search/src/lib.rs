//! Backend-guided evolutionary search.
//!
//! The proposal distribution is intentionally imperfect. The CAD kernel is the
//! constraint solver: proposals that fail, produce invalid topology, or crash a
//! process are rejected and can be archived as reducer inputs.

use brepbloom_backend::{BackendConfig, Trace, run_external};
use brepbloom_gen::{MutationKind, Rng, mutate};
use brepbloom_ir::Program;
use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SearchConfig {
    pub seed: u64,
    pub attempts: usize,
    pub population: usize,
    pub target_score: f64,
    pub archive_dir: Option<PathBuf>,
    pub keep_failures: bool,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self { seed: 1, attempts: 500, population: 24, target_score: 250.0, archive_dir: None, keep_failures: true }
    }
}

#[derive(Debug, Clone)]
pub struct Candidate {
    pub program: Program,
    pub trace: Trace,
    pub score: f64,
}

#[derive(Debug, Clone, Default)]
pub struct SearchReport {
    pub attempts: usize,
    pub backend_runs: usize,
    pub accepted: usize,
    pub rejected: usize,
    pub mutation_errors: usize,
    pub best_score: f64,
    pub best_features: usize,
    pub failure_kinds: std::collections::BTreeMap<String, usize>,
}

pub fn search(seed_program: &Program, backend: &BackendConfig, config: &SearchConfig) -> Result<(Candidate, SearchReport), String> {
    if config.population == 0 { return Err("population must be non-zero".into()); }
    let first_run = run_external(seed_program, backend)?;
    if !first_run.status.success() || !first_run.trace.succeeded() {
        return Err("seed program is not valid under the selected backend".into());
    }
    let mut report = SearchReport { backend_runs: 1, ..SearchReport::default() };
    let first = Candidate { program: seed_program.clone(), score: score(seed_program, &first_run.trace), trace: first_run.trace };
    report.best_score = first.score;
    report.best_features = first.program.features.len();
    let mut population = vec![first.clone()];
    archive_candidate(config.archive_dir.as_deref(), "seed", 0, &first)?;
    let mut rng = Rng::new(config.seed);

    for attempt in 0..config.attempts {
        report.attempts += 1;
        let parent_idx = tournament(&population, &mut rng);
        let parent = &population[parent_idx].program;
        let kind = choose_mutation(&mut rng);
        let mutation_seed = rng.next_u64();
        let mutation = match mutate(parent, kind, mutation_seed) {
            Ok(x) => x,
            Err(_) => { report.mutation_errors += 1; continue; }
        };
        let run = match run_external(&mutation.program, backend) {
            Ok(x) => x,
            Err(e) => {
                report.rejected += 1;
                *report.failure_kinds.entry("backend_protocol".into()).or_default() += 1;
                archive_text(config.archive_dir.as_deref(), "failures", attempt, "protocol.txt", &e)?;
                continue;
            }
        };
        report.backend_runs += 1;
        if !run.status.success() || !run.trace.succeeded() {
            report.rejected += 1;
            let key = run.trace.first_failure().map_or_else(|| "process_exit".to_string(), |x| format!("{}:{}", x.feature_kind, status_name(x.status)));
            *report.failure_kinds.entry(key).or_default() += 1;
            if config.keep_failures {
                archive_failure(config.archive_dir.as_deref(), attempt, &mutation.program, &run.trace)?;
            }
            continue;
        }

        if !geometry_changed(population[parent_idx].trace.final_snapshot(), run.trace.final_snapshot()) {
            report.rejected += 1;
            *report.failure_kinds.entry("no_geometric_change".into()).or_default() += 1;
            continue;
        }
        let candidate = Candidate { score: score(&mutation.program, &run.trace), program: mutation.program, trace: run.trace };
        report.accepted += 1;
        archive_candidate(config.archive_dir.as_deref(), "accepted", attempt, &candidate)?;
        population.push(candidate);
        population.sort_by(|a,b| b.score.partial_cmp(&a.score).unwrap_or(Ordering::Equal));
        population.truncate(config.population);
        let best = &population[0];
        report.best_score = best.score;
        report.best_features = best.program.features.len();
        if best.score >= config.target_score { break; }
    }
    Ok((population.remove(0), report))
}

#[must_use]
pub fn score(program: &Program, trace: &Trace) -> f64 {
    let ir = program.complexity();
    let Some(last) = trace.final_snapshot() else { return f64::NEG_INFINITY; };
    if !trace.succeeded() { return f64::NEG_INFINITY; }
    // Prefer *geometric* complexity. History length has only a tiny weight so
    // no-op transforms cannot game the objective indefinitely.
    0.02 * ir.nominal_score
        + 0.50 * last.faces as f64
        + 0.20 * last.edges as f64
        + 0.10 * last.vertices as f64
        + 3.0 * last.shells as f64
        + 8.0 * last.regions.saturating_sub(1) as f64
        + 0.50 * ir.boolean_count as f64
        + 0.35 * ir.blend_count as f64
}


fn geometry_changed(a: Option<&brepbloom_backend::Snapshot>, b: Option<&brepbloom_backend::Snapshot>) -> bool {
    let (Some(a), Some(b)) = (a,b) else { return true; };
    if (a.bodies,a.regions,a.shells,a.faces,a.edges,a.vertices) != (b.bodies,b.regions,b.shells,b.faces,b.edges,b.vertices) { return true; }
    fn different(x:Option<f64>,y:Option<f64>)->bool{match(x,y){(Some(a),Some(b))=>(a-b).abs()>1e-8*(1.0+a.abs().max(b.abs())),(None,None)=>false,_=>true}}
    if different(a.volume,b.volume)||different(a.area,b.area){return true;}
    match (a.bbox_min,a.bbox_max,b.bbox_min,b.bbox_max) {
        (Some(amin),Some(amax),Some(bmin),Some(bmax)) => {
            [amin.x,amin.y,amin.z,amax.x,amax.y,amax.z].into_iter().zip([bmin.x,bmin.y,bmin.z,bmax.x,bmax.y,bmax.z]).any(|(x,y)|(x-y).abs()>1e-8*(1.0+x.abs().max(y.abs())))
        }
        (None,None,None,None)=>false,
        _=>true,
    }
}

fn tournament(population: &[Candidate], rng: &mut Rng) -> usize {
    let a = rng.range_usize(population.len());
    let b = rng.range_usize(population.len());
    if population[a].score >= population[b].score { a } else { b }
}

fn choose_mutation(rng: &mut Rng) -> MutationKind {
    const KINDS: [MutationKind; 9] = [
        MutationKind::Jitter,
        MutationKind::AddFillet,
        MutationKind::AddChamfer,
        MutationKind::AddHole,
        MutationKind::AddShell,
        MutationKind::AddPattern,
        MutationKind::AddBooleanTool,
        MutationKind::Transform,
        MutationKind::DeleteLeaf,
    ];
    // Deletion is useful for escaping local dead ends but deliberately rarer.
    if rng.bool(0.94) { KINDS[rng.range_usize(KINDS.len()-1)] } else { MutationKind::DeleteLeaf }
}

fn status_name(s: brepbloom_backend::StepStatus) -> &'static str {
    use brepbloom_backend::StepStatus;
    match s { StepStatus::Success=>"success", StepStatus::Failed=>"failed", StepStatus::Unsupported=>"unsupported", StepStatus::Skipped=>"skipped" }
}

fn archive_candidate(root: Option<&Path>, class: &str, n: usize, c: &Candidate) -> Result<(), String> {
    let Some(root)=root else{return Ok(())};
    let dir=root.join(class).join(format!("{n:06}"));fs::create_dir_all(&dir).map_err(|e|e.to_string())?;
    c.program.write(dir.join("program.bbp"))?;c.trace.write(dir.join("trace.bbtrace"))?;
    fs::write(dir.join("score.txt"),format!("{}\n",c.score)).map_err(|e|e.to_string())
}
fn archive_failure(root: Option<&Path>, n: usize, p: &Program, t: &Trace) -> Result<(), String> {
    let Some(root)=root else{return Ok(())};let dir=root.join("failures").join(format!("{n:06}"));fs::create_dir_all(&dir).map_err(|e|e.to_string())?;p.write(dir.join("program.bbp"))?;t.write(dir.join("trace.bbtrace"))
}
fn archive_text(root: Option<&Path>, class:&str,n:usize,name:&str,text:&str)->Result<(),String>{let Some(root)=root else{return Ok(())};let dir=root.join(class).join(format!("{n:06}"));fs::create_dir_all(&dir).map_err(|e|e.to_string())?;fs::write(dir.join(name),text).map_err(|e|e.to_string())}
