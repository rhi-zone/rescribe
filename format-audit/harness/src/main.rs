use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::RefCell; use std::io::Write; use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc; use std::sync::atomic::{AtomicUsize, AtomicU64, Ordering::Relaxed}; use std::time::{Duration, Instant};
struct A; static LIVE: AtomicUsize = AtomicUsize::new(0); static PEAK: AtomicUsize = AtomicUsize::new(0);
fn add(n: usize){ let l = LIVE.fetch_add(n, Relaxed)+n; PEAK.fetch_max(l, Relaxed); }
unsafe impl GlobalAlloc for A {
  unsafe fn alloc(&self,l:Layout)->*mut u8{ add(l.size()); unsafe{System.alloc(l)} }
  unsafe fn dealloc(&self,p:*mut u8,l:Layout){ LIVE.fetch_sub(l.size(),Relaxed); unsafe{System.dealloc(p,l)} }
  unsafe fn realloc(&self,p:*mut u8,l:Layout,n:usize)->*mut u8{ if n>l.size(){add(n-l.size())}else{LIVE.fetch_sub(l.size()-n,Relaxed);} unsafe{System.realloc(p,l,n)} }
}
#[global_allocator] static G: A = A;
#[derive(Clone,Default)] pub struct Sink{ keep: Option<Rc<RefCell<Vec<u8>>>>, n: Rc<RefCell<usize>> }
impl Write for Sink{ fn write(&mut self,b:&[u8])->std::io::Result<usize>{ *self.n.borrow_mut()+=b.len(); if let Some(k)=&self.keep{k.borrow_mut().extend_from_slice(b)} Ok(b.len()) } fn flush(&mut self)->std::io::Result<()>{Ok(())} }
pub struct Fmt { pub ast: fn(&[u8])->(String,Vec<u8>,usize), pub parse_only: fn(&[u8]), pub events: fn(&[u8], &mut dyn FnMut(Option<String>), bool)->bool,
  pub stream: fn(&[u8], usize, Rc<RefCell<Vec<String>>>, bool, Rc<RefCell<(usize,usize)>>), pub write: fn(&[u8])->Vec<u8>, pub write_scale: fn(&[u8])->(usize,usize,usize), pub doc: fn(&str)->Result<rescribe_core::Document,String>, pub wr: fn(&rescribe_core::Document)->Result<(Vec<u8>,usize),String> }
macro_rules! evs { (ev,$D:ty)=>{ |i:&[u8],f:&mut dyn FnMut(Option<String>),dbg:bool|{ for e in <$D as rescribe_format_api::Events>::events(i){ f(if dbg {Some(format!("{e:?}"))} else {None}); } true } }; (noev,$D:ty)=>{ |_i:&[u8],_f:&mut dyn FnMut(Option<String>),_d:bool| false }; }
macro_rules! fmt { ($m:ident,$n:expr,$D:ty,$k:ident,$doc:expr,$wr:expr)=>{ pub mod $m { use super::*; use rescribe_format_api::*; type E=<$D as StreamingParse>::Event;
 pub fn fmt()->Fmt{ Fmt{
  ast: |i|{ let (d,g)=<$D as Parse>::parse(i); (format!("{d:?}"), Emit::emit(&d), g.len()) },
  parse_only: |i|{ let d=<$D as Parse>::parse(i); std::hint::black_box(&d); },
  events: evs!($k,$D),
  stream: |i,c,out,dbg,cnt|{ let cn=cnt.clone(); let mut p=<$D as StreamingParse>::streaming_parser(move |e:E|{ cn.borrow_mut().0+=1; if dbg{ out.borrow_mut().push(format!("{e:?}")) } });
     for ch in i.chunks(c.max(1)){ p.feed(ch); } let n=cnt.borrow().0; cnt.borrow_mut().1=n; let _=p.finish(); },
  write: |i|{ let k=Rc::new(RefCell::new(vec![])); let w=Rc::new(RefCell::new(<$D as StreamingWrite>::writer(Sink{keep:Some(k.clone()),..Default::default()})));
     { let w2=w.clone(); let mut p=<$D as StreamingParse>::streaming_parser(move |e:E|{ let _=w2.borrow_mut().write_event(e); }); p.feed(i); let _=p.finish(); }
     let w=Rc::try_unwrap(w).ok().unwrap().into_inner(); let _=w.finish(); let r=k.borrow().clone(); r },
  write_scale: |i|{ let mut evs:Vec<E>=vec![]; { let v=Rc::new(RefCell::new(vec![])); let v2=v.clone(); let mut p=<$D as StreamingParse>::streaming_parser(move |e:E| v2.borrow_mut().push(e)); p.feed(i); let _=p.finish(); evs.append(&mut v.borrow_mut()); }
     let evs:std::collections::VecDeque<E>=evs.into(); let s=Sink::default(); let mut w=<$D as StreamingWrite>::writer(s.clone()); let l0=LIVE.load(Relaxed); PEAK.store(l0,Relaxed);
     for e in evs { let _=w.write_event(e); } let pre=*s.n.borrow(); let _=w.finish(); (PEAK.load(Relaxed).saturating_sub(l0),pre,*s.n.borrow()) },
  doc: $doc, wr: $wr } } } } }
mod ir { use super::*; include!("ir.rs"); }
mod formats { use super::*; include!("formats.rs"); }
static DEAD: AtomicU64=AtomicU64::new(u64::MAX);
fn now()->u64{ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64 }
fn guard<T>(f:impl FnOnce()->T)->Result<T,String>{ let r=catch_unwind(AssertUnwindSafe(f)); r.map_err(|e| e.downcast_ref::<String>().cloned().or(e.downcast_ref::<&str>().map(|s|s.to_string())).unwrap_or("panic".into())+&LOC.with(|l|format!(" @ {}",l.borrow()))) }
thread_local!{ static LOC: RefCell<String> = RefCell::new(String::new()); }
fn sc(f:impl FnOnce())->(usize,u128){ let l=LIVE.load(Relaxed); PEAK.store(l,Relaxed); let t=Instant::now(); f(); let e=t.elapsed().as_millis(); (PEAK.load(Relaxed).saturating_sub(l),e) }
fn main(){ std::panic::set_hook(Box::new(|i| LOC.with(|l| *l.borrow_mut()=i.location().map(|x|format!("{}:{}",x.file().rsplit("/crates/").next().unwrap_or(""),x.line())).unwrap_or_default())));
 std::thread::spawn(||loop{ std::thread::sleep(Duration::from_millis(100)); if now()>DEAD.load(Relaxed){ std::process::exit(99) } });
 let a:Vec<String>=std::env::args().collect(); let f=formats::get(&a[1]).expect("format"); let out=std::io::stdout();
 let say=|v:serde_json::Value|{ let mut o=out.lock(); writeln!(o,"{v}").unwrap(); o.flush().unwrap(); };
 let stage=|s:&str|{ let mut o=out.lock(); writeln!(o,"@{s}").unwrap(); o.flush().unwrap(); };
 match a[2].as_str(){
 "check"=> for p in std::io::stdin().lines(){ let p=p.unwrap(); let b=std::fs::read(&p).unwrap(); let heavy=p.contains("/deep/"); DEAD.store(now()+(if heavy {2500} else {4000}),Relaxed); stage(&format!("file {p}"));
   let mut j=serde_json::json!({"file":p}); let mut err=vec![]; let t=Instant::now();
   if heavy { stage("parse"); if let Err(e)=guard(||(f.parse_only)(&b)){err.push(format!("parse: {e}"))} j["parse_ms"]=(t.elapsed().as_millis() as u64).into();
     stage("events"); if let Err(e)=guard(||(f.events)(&b,&mut |_|{},false)){err.push(format!("events: {e}"))}
     stage("stream"); if let Err(e)=guard(||(f.stream)(&b,4096,Default::default(),false,Default::default())){err.push(format!("StreamingParser: {e}"))} }
   else { stage("parse"); match guard(||(f.ast)(&b)){ Err(e)=>err.push(format!("parse/emit: {e}")), Ok((d,em,g))=>{ stage("reparse"); match guard(||(f.ast)(&em)){Ok((d2,_,_))=>{j["ast2"]=d2.into();},Err(e)=>err.push(format!("reparse: {e}"))}
        j["emit"]=String::from_utf8_lossy(&em).into(); j["ast"]=d.into(); j["diags"]=g.into(); } }
     stage("events"); let mut v=vec![]; match guard(||(f.events)(&b,&mut |e| v.push(e.unwrap()),true)){Err(e)=>err.push(format!("events: {e}")),Ok(true)=>j["events"]=v.into(),_=>{}}
     let mut ss=serde_json::Map::new(); for c in [1usize,7,1<<30]{ stage(&format!("stream{c}")); let o=Rc::new(RefCell::new(vec![])); match guard(||(f.stream)(&b,c,o.clone(),true,Default::default())){Err(e)=>err.push(format!("StreamingParser(chunk {c}): {e}")),Ok(_)=>{ss.insert(c.to_string(),o.borrow().clone().into());}} } j["stream"]=ss.into();
     stage("writer"); match guard(||(f.write)(&b)){Err(e)=>err.push(format!("Writer: {e}")),Ok(w)=>j["writer"]=String::from_utf8_lossy(&w).into()}
     stage("rescribe"); if let Ok(s)=std::str::from_utf8(&b){ match guard(||(f.doc)(s)){Err(e)=>err.push(format!("rescribe: {e}")),Ok(Ok(d))=>{ if let Ok(Ok(r))=guard(||rescribe_fmt_pandoc_json::emit(&d)){ j["pandoc"]=String::from_utf8_lossy(&r.value).into(); } },Ok(Err(e))=>{j["rescribe_err"]=e.into();}} } }
   j["errors"]=err.into(); DEAD.store(u64::MAX,Relaxed); say(j); },
 "nest"=>{ DEAD.store(now()+25000,Relaxed); ir::nest(&f,&say); }
 "ir"=>{ DEAD.store(now()+55000,Relaxed); ir::run(&f,&say); }
 "scale"=>{ let b=std::fs::read(&a[3]).unwrap(); let api=a[4].as_str(); let n:usize=a[5].parse().unwrap(); let mut i=Vec::with_capacity(n+b.len()); while i.len()<n { i.extend_from_slice(&b); }
   DEAD.store(now()+12000,Relaxed);
   let r=guard(||match api { "parse"=>{ let (p,t)=sc(||(f.parse_only)(&i)); serde_json::json!({"peak":p,"ms":t as u64,"n":i.len()}) }
    "events"=>{ let mut first=None; let l=LIVE.load(Relaxed); let mut c=0usize; let mut ok=false; let st=Instant::now(); let mut ft=0; let (p,t)=sc(||{ ok=(f.events)(&i,&mut |_|{ if first.is_none(){ first=Some(PEAK.load(Relaxed).saturating_sub(l)); ft=st.elapsed().as_micros() } c+=1; },false); }); serde_json::json!({"peak":p,"ms":t as u64,"n":i.len(),"first_peak":first,"first_us":ft as u64,"count":c,"exists":ok}) }
    "stream"=>{ let c=Rc::new(RefCell::new((0,0))); let c2=c.clone(); let (p,t)=sc(||(f.stream)(&i,4096,Default::default(),false,c2)); let c=c.borrow(); serde_json::json!({"peak":p,"ms":t as u64,"n":i.len(),"count":c.0,"before_finish":c.1}) }
    _=>{ let (p,pre,tot)=(f.write_scale)(&i); serde_json::json!({"peak":p,"n":i.len(),"before_finish":pre,"count":tot}) } });
   say(match r{Ok(v)=>v,Err(e)=>serde_json::json!({"error":e})}); }
 _=>panic!() } }
