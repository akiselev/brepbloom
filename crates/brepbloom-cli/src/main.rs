use brepbloom_backend::{BackendConfig, Trace, mock_trace, run_external};
use brepbloom_cadfs::import_str;
use brepbloom_corpus::CorpusModel;
use brepbloom_diff::{DiffConfig, compare};
use brepbloom_dataset::{ExportStats, append_trajectory, write_manifest};
use brepbloom_gen::{GenerationConfig, Generator, MutationKind, crossover, mutate};
use brepbloom_ir::Program;
use brepbloom_reduce::reduce_backend_failure;
use brepbloom_search::{SearchConfig, search};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

fn main(){if let Err(e)=run(){eprintln!("brepbloom: {e}");std::process::exit(2)}}
fn run()->Result<(),String>{let args:Vec<String>=env::args().skip(1).collect();let Some(cmd)=args.first().map(String::as_str)else{return help()};let a=&args[1..];match cmd{
 "help"|"--help"|"-h"=>help(),"import-cadfs"=>cmd_import(a),"batch-import"=>cmd_batch_import(a),"validate"=>cmd_validate(a),"inspect"=>cmd_inspect(a),"mine"=>cmd_mine(a),"generate"=>cmd_generate(a),"batch-generate"=>cmd_batch_generate(a),"mutate"=>cmd_mutate(a),"crossover"=>cmd_crossover(a),"execute"=>cmd_execute(a),"diff"=>cmd_diff(a),"reduce"=>cmd_reduce(a),"search"=>cmd_search(a),"dataset"=>cmd_dataset(a),"batch-execute"=>cmd_batch_execute(a),x=>Err(format!("unknown command {x}; run `brepbloom help`"))}}
fn help()->Result<(),String>{println!(r#"BrepBloom — corpus-guided CAD program generation

USAGE
  brepbloom import-cadfs INPUT.fs --out OUTPUT.bbp
  brepbloom batch-import CADFS_DIR --out PROGRAM_DIR
  brepbloom validate PROGRAM.bbp
  brepbloom inspect PROGRAM.bbp
  brepbloom mine PROGRAM_DIR --out corpus.bbcorpus
  brepbloom generate [--corpus FILE] [--seed N] [--min N] [--max N] [--score X] --out PROGRAM.bbp
  brepbloom batch-generate --corpus FILE --count N --out DIR [--seed N]
  brepbloom mutate PROGRAM.bbp --kind KIND [--seed N] --out OUTPUT.bbp
  brepbloom crossover A.bbp B.bbp [--seed N] --out OUTPUT.bbp
  brepbloom execute PROGRAM.bbp (--mock | --backend EXE) --trace OUTPUT.bbtrace [--export-dir DIR] [--backend-arg ARG ...]
  brepbloom diff LEFT.bbtrace RIGHT.bbtrace [--final-only] [--atol X] [--rtol X]
  brepbloom reduce PROGRAM.bbp --backend EXE --out MIN.bbp [--backend-arg ARG ...]
  brepbloom search SEED.bbp --backend EXE --out BEST.bbp [--attempts N] [--population N] [--target X] [--archive DIR]
  brepbloom dataset PROGRAM_DIR TRACE_DIR --out trajectories.jsonl [--include-failures]
  brepbloom batch-execute PROGRAM_DIR --backend EXE --trace-dir DIR [--export-root DIR] [--workers N]

MUTATION KINDS
  jitter add-fillet add-chamfer add-hole add-shell add-pattern add-boolean transform delete-leaf
"#);Ok(())}
fn cmd_import(a:&[String])->Result<(),String>{let input=pos(a,0)?;let out=opt(a,"--out").ok_or("--out required")?;let text=fs::read_to_string(input).map_err(|e|e.to_string())?;let name=Path::new(input).file_stem().and_then(|x|x.to_str()).unwrap_or("cadfs");let r=import_str(name,&text);r.program.write(out)?;println!("imported {}: {} features, {} recognized calls, {} opaque, {} diagnostic(s)",name,r.program.features.len(),r.recognized_calls,r.preserved_opaque,r.diagnostics.len());for d in r.diagnostics.iter().take(20){println!("  @{} {}",d.offset,d.message)}Ok(())}
fn cmd_batch_import(a:&[String])->Result<(),String>{let root=PathBuf::from(pos(a,0)?);let out=PathBuf::from(opt(a,"--out").ok_or("--out required")?);fs::create_dir_all(&out).map_err(|e|e.to_string())?;let files=find_ext(&root,&["fs","txt"])?;let mut ok=0;let mut opaque=0usize;for f in &files{let text=fs::read_to_string(f).map_err(|e|e.to_string())?;let name=f.file_stem().and_then(|x|x.to_str()).unwrap_or("cadfs");let r=import_str(name,&text);let rel=f.strip_prefix(&root).unwrap_or(f);let mut dst=out.join(rel);dst.set_extension("bbp");if let Some(parent)=dst.parent(){fs::create_dir_all(parent).map_err(|e|e.to_string())?}r.program.write(&dst)?;opaque+=r.preserved_opaque;ok+=1;}println!("imported {ok}/{} files; {opaque} opaque feature records",files.len());Ok(())}
fn cmd_validate(a:&[String])->Result<(),String>{let p=Program::read(pos(a,0)?)?;match p.validate(){Ok(())=>{println!("valid IR: {} features",p.features.len());Ok(())},Err(es)=>{for e in &es{println!("INVALID {e}")}Err(format!("{} validation error(s)",es.len()))}}}
fn cmd_inspect(a:&[String])->Result<(),String>{let p=Program::read(pos(a,0)?)?;let c=p.complexity();println!("name: {}\nfeatures: {}\nsketch entities: {}\nbooleans: {}\nblends: {}\npattern instances: {}\ndependency depth: {}\nopaque: {}\nnominal score: {:.2}",p.name,c.feature_count,c.sketch_entity_count,c.boolean_count,c.blend_count,c.pattern_instances,c.dependency_depth,c.opaque_count,c.nominal_score);for n in &p.features{println!("{:>5} {:<24} {:<18} deps={:?}",n.id,n.name,n.feature.kind(),n.feature.dependencies())}Ok(())}
fn cmd_mine(a:&[String])->Result<(),String>{let root=PathBuf::from(pos(a,0)?);let out=opt(a,"--out").ok_or("--out required")?;let files=find_ext(&root,&["bbp"])?;let mut model=CorpusModel::default();let mut bad=0;for f in files{match Program::read(&f){Ok(p)=>model.observe_program(&p),Err(e)=>{bad+=1;eprintln!("skip {}: {e}",f.display())}}}model.write(out)?;println!("mined {} programs / {} features; {} unreadable",model.programs,model.features,bad);for(m,n)in model.top_motifs(10){println!("  {:>8}  {}",n,m.join(" -> "))}Ok(())}
fn gen_cfg(a:&[String])->GenerationConfig{GenerationConfig{min_features:opt_num(a,"--min").unwrap_or(12),max_features:opt_num(a,"--max").unwrap_or(48),target_score:opt_num(a,"--score").unwrap_or(45.0),adversarial_probability:opt_num(a,"--adversarial").unwrap_or(GenerationConfig::default().adversarial_probability),..GenerationConfig::default()}}
fn cmd_generate(a:&[String])->Result<(),String>{let out=opt(a,"--out").ok_or("--out required")?;let seed=opt_num(a,"--seed").unwrap_or(1u64);let corpus=opt(a,"--corpus").map(CorpusModel::read).transpose()?;let mut g=Generator::new(seed,corpus.as_ref(),gen_cfg(a));let x=g.generate(opt(a,"--name").unwrap_or("generated"));x.program.validate().map_err(|e|format!("generator produced invalid IR: {e:?}"))?;x.program.write(out)?;println!("generated {} features; score {:.2}; {} proposal records",x.program.features.len(),x.program.complexity().nominal_score,x.proposals.len());Ok(())}
fn cmd_batch_generate(a:&[String])->Result<(),String>{let corpus=CorpusModel::read(opt(a,"--corpus").ok_or("--corpus required")?)?;let count:usize=opt_num(a,"--count").ok_or("--count required")?;let out=PathBuf::from(opt(a,"--out").ok_or("--out required")?);fs::create_dir_all(&out).map_err(|e|e.to_string())?;let base:u64=opt_num(a,"--seed").unwrap_or(1);for i in 0..count{let seed=base.wrapping_add(i as u64*0x9e37_79b9);let mut g=Generator::new(seed,Some(&corpus),gen_cfg(a));let p=g.generate(&format!("generated_{i:06}")).program;p.write(out.join(format!("{i:06}.bbp")))?;}println!("generated {count} programs in {}",out.display());Ok(())}
fn cmd_mutate(a:&[String])->Result<(),String>{let p=Program::read(pos(a,0)?)?;let kind=parse_mut(opt(a,"--kind").ok_or("--kind required")?)?;let seed=opt_num(a,"--seed").unwrap_or(1);let x=mutate(&p,kind,seed)?;x.program.validate().map_err(|e|format!("mutation invalid: {e:?}"))?;x.program.write(opt(a,"--out").ok_or("--out required")?)?;println!("{}",x.description);Ok(())}
fn cmd_crossover(a:&[String])->Result<(),String>{let x=Program::read(pos(a,0)?)?;let y=Program::read(pos(a,1)?)?;let p=crossover(&x,&y,opt_num(a,"--seed").unwrap_or(1))?;p.validate().map_err(|e|format!("crossover invalid: {e:?}"))?;p.write(opt(a,"--out").ok_or("--out required")?)?;println!("crossover: {} + {} -> {} features",x.features.len(),y.features.len(),p.features.len());Ok(())}
fn backend_cfg(a:&[String])->Result<BackendConfig,String>{let exe=opt(a,"--backend").ok_or("--backend required")?;let mut c=BackendConfig::new(exe);c.args=opts(a,"--backend-arg");c.export_dir=opt(a,"--export-dir").map(PathBuf::from);Ok(c)}
fn cmd_execute(a:&[String])->Result<(),String>{let p=Program::read(pos(a,0)?)?;let trace_path=opt(a,"--trace").ok_or("--trace required")?;let t=if flag(a,"--mock"){mock_trace(&p)}else{let r=run_external(&p,&backend_cfg(a)?)?;println!("backend exit: {}; stdout={}B stderr={}B",r.status,r.stdout.len(),r.stderr.len());r.trace};t.write(trace_path)?;println!("trace: {} snapshots, succeeded={}",t.snapshots.len(),t.succeeded());if let Some(f)=t.first_failure(){println!("first failure: feature {} {}: {}",f.feature_id,f.feature_kind,f.message)}Ok(())}
fn cmd_diff(a:&[String])->Result<(),String>{let x=Trace::read(pos(a,0)?)?;let y=Trace::read(pos(a,1)?)?;let cfg=DiffConfig{absolute:opt_num(a,"--atol").unwrap_or(1e-7),relative:opt_num(a,"--rtol").unwrap_or(1e-6),compare_each_step:!flag(a,"--final-only"),..DiffConfig::default()};let r=compare(&x,&y,cfg);println!("{}",r.summary());for m in r.mismatches.iter().take(100){println!("  step {} feature {} {}: {} vs {}{}",m.step,m.feature_id,m.field,m.left,m.right,m.delta.map(|x|format!(" Δ={x}" )).unwrap_or_default())}if r.equivalent(){Ok(())}else{Err("traces differ".into())}}
fn cmd_reduce(a:&[String])->Result<(),String>{let p=Program::read(pos(a,0)?)?;let cfg=backend_cfg(a)?;let (r,s)=reduce_backend_failure(&p,&cfg)?;r.write(opt(a,"--out").ok_or("--out required")?)?;println!("reduced {} -> {} features in {} predicate runs ({} accepted, {} parameter shrinks)",s.original_features,s.final_features,s.tests,s.accepted,s.parameter_shrinks);Ok(())}
fn cmd_search(a:&[String])->Result<(),String>{
    let seed_program=Program::read(pos(a,0)?)?;
    let backend=backend_cfg(a)?;
    let cfg=SearchConfig{
        seed:opt_num(a,"--seed").unwrap_or(1),
        attempts:opt_num(a,"--attempts").unwrap_or(500),
        population:opt_num(a,"--population").unwrap_or(24),
        target_score:opt_num(a,"--target").unwrap_or(250.0),
        archive_dir:opt(a,"--archive").map(PathBuf::from),
        keep_failures:!flag(a,"--discard-failures"),
    };
    let(best,report)=search(&seed_program,&backend,&cfg)?;
    best.program.write(opt(a,"--out").ok_or("--out required")?)?;
    if let Some(path)=opt(a,"--best-trace"){best.trace.write(path)?;}
    println!("search: attempts={} backend_runs={} accepted={} rejected={} mutation_errors={} best_score={:.2} best_features={}",report.attempts,report.backend_runs,report.accepted,report.rejected,report.mutation_errors,report.best_score,report.best_features);
    for(k,v)in report.failure_kinds{println!("  failure {:>6}  {k}",v);}
    Ok(())
}
fn cmd_batch_execute(a:&[String])->Result<(),String>{
    let root=PathBuf::from(pos(a,0)?);
    let trace_root=PathBuf::from(opt(a,"--trace-dir").ok_or("--trace-dir required")?);
    let export_root=opt(a,"--export-root").map(PathBuf::from);
    let workers:usize=opt_num(a,"--workers").unwrap_or_else(||std::thread::available_parallelism().map(|n|n.get()).unwrap_or(1));
    if workers==0{return Err("--workers must be > 0".into())}
    fs::create_dir_all(&trace_root).map_err(|e|e.to_string())?;
    if let Some(x)=&export_root{fs::create_dir_all(x).map_err(|e|e.to_string())?;}
    let base_cfg=backend_cfg(a)?;
    let jobs:VecDeque<PathBuf>=find_ext(&root,&["bbp"])?.into();
    let total=jobs.len();let queue=Arc::new(Mutex::new(jobs));
    let results=Arc::new(Mutex::new((0usize,0usize,0usize)));
    let mut handles=Vec::new();
    for _ in 0..workers{
        let queue=Arc::clone(&queue);let results=Arc::clone(&results);let root=root.clone();let trace_root=trace_root.clone();let export_root=export_root.clone();let base_cfg=base_cfg.clone();
        handles.push(std::thread::spawn(move||{
            loop{
                let job={let mut q=queue.lock().expect("batch queue poisoned");q.pop_front()};
                let Some(path)=job else{break};
                let rel=path.strip_prefix(&root).unwrap_or(&path);let mut trace_path=trace_root.join(rel);trace_path.set_extension("bbtrace");if let Some(parent)=trace_path.parent(){let _=fs::create_dir_all(parent);}
                let outcome=(||->Result<bool,String>{let program=Program::read(&path)?;let mut cfg=base_cfg.clone();if let Some(er)=&export_root{let mut d=er.join(rel);d.set_extension("");fs::create_dir_all(&d).map_err(|e|e.to_string())?;cfg.export_dir=Some(d);}let run=run_external(&program,&cfg)?;run.trace.write(&trace_path)?;Ok(run.status.success()&&run.trace.succeeded())})();
                let mut r=results.lock().expect("batch results poisoned");match outcome{Ok(true)=>r.0+=1,Ok(false)=>r.1+=1,Err(e)=>{r.2+=1;eprintln!("batch error {}: {e}",path.display());}}
            }
        }));
    }
    for h in handles{h.join().map_err(|_|"batch worker panicked".to_string())?;}
    let r=results.lock().map_err(|_|"batch results poisoned".to_string())?;println!("batch-execute: total={total} success={} backend-failure={} protocol-error={}",r.0,r.1,r.2);if r.2>0{Err(format!("{} protocol/read error(s)",r.2))}else{Ok(())}
}

fn cmd_dataset(a:&[String])->Result<(),String>{
    let program_root=PathBuf::from(pos(a,0)?);
    let trace_root=PathBuf::from(pos(a,1)?);
    let out=PathBuf::from(opt(a,"--out").ok_or("--out required")?);
    if out.exists(){fs::remove_file(&out).map_err(|e|e.to_string())?;}
    let files=find_ext(&program_root,&["bbp"])?;
    let mut total=ExportStats::default();
    for program_path in files{
        let rel=program_path.strip_prefix(&program_root).unwrap_or(&program_path);
        let mut trace_path=trace_root.join(rel);trace_path.set_extension("bbtrace");
        if !trace_path.exists(){eprintln!("skip {}: missing {}",program_path.display(),trace_path.display());continue;}
        let program=Program::read(&program_path)?;let trace=Trace::read(&trace_path)?;
        let st=append_trajectory(&program,&trace,&out,flag(a,"--include-failures"))?;
        total.programs+=st.programs;total.records+=st.records;total.skipped_failed_steps+=st.skipped_failed_steps;
    }
    let manifest=out.with_extension("manifest.txt");write_manifest(&manifest,&total,&program_root.display().to_string())?;
    println!("dataset: programs={} records={} skipped_failed_steps={} -> {}",total.programs,total.records,total.skipped_failed_steps,out.display());
    Ok(())
}
fn parse_mut(s:&str)->Result<MutationKind,String>{match s{"jitter"=>Ok(MutationKind::Jitter),"add-fillet"=>Ok(MutationKind::AddFillet),"add-chamfer"=>Ok(MutationKind::AddChamfer),"add-hole"=>Ok(MutationKind::AddHole),"add-shell"=>Ok(MutationKind::AddShell),"add-pattern"=>Ok(MutationKind::AddPattern),"add-boolean"=>Ok(MutationKind::AddBooleanTool),"transform"=>Ok(MutationKind::Transform),"delete-leaf"=>Ok(MutationKind::DeleteLeaf),_=>Err(format!("bad mutation kind {s}"))}}
fn pos<'a>(a: &'a [String], index: usize) -> Result<&'a str, String> {
    let mut positionals = Vec::new();
    let mut i = 0;
    while i < a.len() {
        let token = &a[i];
        if token.starts_with('-') {
            // Boolean flags consume no following value; all other known options do.
            if matches!(token.as_str(), "--mock" | "--final-only" | "--discard-failures" | "--include-failures") {
                i += 1;
            } else {
                i += if i + 1 < a.len() { 2 } else { 1 };
            }
            continue;
        }
        positionals.push(token.as_str());
        i += 1;
    }
    positionals.get(index).copied().ok_or_else(|| format!("missing positional argument {}", index + 1))
}
fn opt<'a>(a:&'a[String],key:&str)->Option<&'a str>{a.iter().position(|x|x==key).and_then(|i|a.get(i+1)).map(String::as_str)}
fn opts(a:&[String],key:&str)->Vec<String>{let mut out=Vec::new();let mut i=0;while i<a.len(){if a[i]==key{if let Some(x)=a.get(i+1){out.push(x.clone());i+=2;continue}}i+=1}out}
fn flag(a:&[String],key:&str)->bool{a.iter().any(|x|x==key)}
fn opt_num<T:std::str::FromStr>(a:&[String],key:&str)->Option<T>{opt(a,key).and_then(|x|x.parse().ok())}
fn find_ext(root:&Path,exts:&[&str])->Result<Vec<PathBuf>,String>{let mut out=Vec::new();fn walk(p:&Path,exts:&[&str],out:&mut Vec<PathBuf>)->Result<(),String>{if p.is_dir(){for e in fs::read_dir(p).map_err(|e|e.to_string())?{walk(&e.map_err(|e|e.to_string())?.path(),exts,out)?}}else if p.extension().and_then(|x|x.to_str()).is_some_and(|x|exts.iter().any(|e|x.eq_ignore_ascii_case(e))){out.push(p.to_path_buf())}Ok(())}walk(root,exts,&mut out)?;out.sort();Ok(out)}
