use rescribe_core::{Document,Node};
const ATOMS:&[&str]=&["*","**","***","_","__","/","//","'","''","'''","\"","=","==","`","``","```","#","##","-","--","---","----","-----","+","|","||","^","^^","~","~~",",",",,","{","}","{{","}}","{{{","}}}","{*}","[","]","[[","]]","<",">","<<",">>","<<<","<b>","</b>","<nowiki>","</code>","&","&amp;","&lt;","\\","\\\\","\\n","%","%%","%%%","$","$$","@","@@","@b{x}",":","::",";","!","!!","?","??","(",")","((","))",".","..","1.","1)","a)","- a","* a","# a","> a","= a","== a ==","h1. a","bq. a","{code}","{noformat}","[a|b]","[[a|b]]","[a](b)","{a:b}","http://a.b","http://a.b.","a@b.c","WikiWord","#Anchor","!a.png!","B<a>","E<lt>","=cut","\\fB","\\begin{a}","[b]","[/b]","[1]","[^1]","(2001)","C:\\.git","\\\\srv\\x",":a:","|a|","^ a","<!--","-->","/*","*/","~a","é*","*é","日__"];
fn t(s:&str)->Node{ Node::new("text").prop("content",s) }
fn w(k:&str,c:Vec<Node>)->Node{ Node::new(k).children(c) }
fn p(c:Vec<Node>)->Node{ w("paragraph",c) }
fn link(c:Vec<Node>)->Node{ w("link",c).prop("url","http://e.x/y") }
fn norm(s:&str)->String{ s.split_whitespace().collect::<Vec<_>>().join(" ") }
fn flat(n:&Node,marks:bool,o:&mut String){ let k=n.kind.as_str();
 let block=matches!(k,"paragraph"|"heading"|"list_item"|"list"|"blockquote"|"table"|"table_row"|"table_cell"|"table_header"|"code_block"|"div"|"footnote_def"|"figure"|"document");
 if k=="line_break"||k=="soft_break"||block{o.push(' ')}
 let m=marks&&matches!(k,"strong"|"emphasis"|"link"|"heading"|"list_item"|"blockquote"|"code"|"code_block"|"table"|"strikeout"|"superscript"|"subscript"|"horizontal_rule"|"image"|"raw_inline"|"raw_block");
 if m{o.push_str(&format!("⟨{k}:"));if k=="link"{o.push_str(n.props.get_str("url").unwrap_or(""));o.push(' ')}}
 if let Some(c)=n.props.get_str("content"){o.push_str(c)} for c in &n.children{flat(c,marks,o)}
 if m{o.push('⟩')} if block{o.push(' ')} }
fn text(d:&Document,marks:bool)->String{ let mut s=String::new(); for n in &d.content.children{flat(n,marks,&mut s)} norm(&s) }
pub fn run(f:&Fmt,say:&dyn Fn(serde_json::Value)){
 let shapes:Vec<(&str,fn(&str)->Vec<Node>)>=vec![
  ("split text",|x|{ let mut v:Vec<Node>=vec![]; let cs:Vec<char>=x.chars().collect(); for c in &cs { v.push(t(&c.to_string())); } vec![p(v),p(vec![t("zz")])] }),
  ("side by side",|x|vec![p(vec![t("q "),w("strong",vec![w("emphasis",vec![t(x)])]),w("strong",vec![w("emphasis",vec![t("mm")])]),t(" r")])]),
  ("nested both ends",|x|vec![p(vec![w("strong",vec![w("emphasis",vec![t(x)]),t("mm"),w("emphasis",vec![t("nn")])]),t(" r")])]),
  ("code in strong",|x|vec![p(vec![t("q "),w("strong",vec![Node::new("code").prop("content",x)]),t(" r")])]),
  ("paragraph",|x|vec![p(vec![t(x)])]),
  ("strong",|x|vec![p(vec![t("q "),w("strong",vec![t(x)]),t(" r")])]),
  ("emphasis",|x|vec![p(vec![t("q "),w("emphasis",vec![t(x)]),t(" r")])]),
  ("before strong",|x|vec![p(vec![t(x),w("strong",vec![t("mm")]),t(" r")])]),
  ("after strong",|x|vec![p(vec![t("q "),w("strong",vec![t("mm")]),t(x)])]),
  ("link label",|x|vec![p(vec![t("q "),link(vec![t(x)]),t(" r")])]),
  ("before link",|x|vec![p(vec![t(x),link(vec![t("mm")]),t(" r")])]),
  ("after link",|x|vec![p(vec![t("q "),link(vec![t("mm")]),t(x)])]),
  ("heading",|x|vec![w("heading",vec![t(x)]).prop("level",1i64),p(vec![t("zz")])]),
  ("list item",|x|vec![w("list",vec![w("list_item",vec![p(vec![t(x)])]),w("list_item",vec![p(vec![t("zz")])])]).prop("ordered",false)]),
  ("quote",|x|vec![w("blockquote",vec![p(vec![t(x)])])]),
  ("table cell",|x|vec![w("table",vec![w("table_row",vec![w("table_header",vec![t("hh")]),w("table_header",vec![t("ii")])]),w("table_row",vec![w("table_cell",vec![t(x)]),w("table_cell",vec![t("zz")])])])]),
  ("inline code",|x|vec![p(vec![t("q "),Node::new("code").prop("content",x),t(" r")])]),
  ("code block",|x|vec![Node::new("code_block").prop("content",x),p(vec![t("zz")])]) ];
 let mut n=0; let mut warned=0;
 for (name,mk) in &shapes {
  let base=Document::new().with_content(w("document",mk("ab")));
  let ok=guard(||(f.wr)(&base)).ok().and_then(|r|r.ok()).and_then(|(b,_)|String::from_utf8(b).ok()).and_then(|b|guard(||(f.doc)(&b)).ok()).and_then(|r|r.ok());
  let Some(b0)=ok else { say(serde_json::json!({"shape":name,"unsupported":true})); continue };
  if text(&b0,false)!=text(&base,false){ say(serde_json::json!({"shape":name,"unsupported":true,"got":text(&b0,true)})); continue }
  let marks0=text(&b0,true);
  for a in ATOMS { for x in [a.to_string(),format!("ab{a}"),format!("{a}ab"),format!("ab {a} cd"),format!("ab{a}cd")] { n+=1;
   let d=Document::new().with_content(w("document",mk(&x)));
   let (by,wn)=match guard(||(f.wr)(&d)){Ok(Ok(v))=>v,Ok(Err(e))|Err(e)=>{say(serde_json::json!({"shape":name,"x":x,"kind":"error","got":e}));continue}};
   let out=String::from_utf8_lossy(&by).into_owned();
   let back=match guard(||(f.doc)(&out)){Ok(Ok(v))=>v,Ok(Err(e))|Err(e)=>{say(serde_json::json!({"shape":name,"x":x,"kind":"error","out":out,"got":e}));continue}};
   let (want,got)=(text(&d,false),text(&back,false));
   let kind=if want!=got {"text"} else { let g=text(&back,true); if g!=norm(&marks0.replace("ab",&x)) && g!=text(&d,true) {"structure"} else {continue} };
   if wn>0 { warned+=1; continue }
   say(serde_json::json!({"shape":name,"x":x,"kind":kind,"out":out,"got":text(&back,true)})); } } }
 say(serde_json::json!({"total":n,"warned":warned})); }
// Nests one container in itself and compares output sizes: anything past linear growth is a writer bug.
pub fn nest(f:&Fmt,say:&dyn Fn(serde_json::Value)){
 let tx="a \\ | * _ { } [ ] < & ' \" b";
 let kinds:Vec<(&str,fn(Node)->Node)>=vec![
  ("table cell",|n|w("table",vec![w("table_row",vec![w("table_cell",vec![n]),w("table_cell",vec![p(vec![t("z")])])])])),
  ("list",|n|w("list",vec![w("list_item",vec![p(vec![t("y")]),n])]).prop("ordered",false)),
  ("quote",|n|w("blockquote",vec![n])),
  ("div",|n|w("div",vec![n])),
  ("footnote",|n|w("footnote_def",vec![n]).prop("label","1")),
  ("strong/emphasis",|n|p(vec![w("strong",vec![w("emphasis",n.children)])])),
  ("link",|n|p(vec![link(n.children)])),
  ("span",|n|p(vec![w("span",n.children)])) ];
 for (name,mk) in kinds { let mut sz=vec![]; let mut ms=0;
  for depth in [6usize,12,18,20] { let mut n=p(vec![t(tx)]); for _ in 0..depth { n=mk(n); }
   let d=Document::new().with_content(w("document",vec![n])); let s=std::time::Instant::now();
   match guard(||(f.wr)(&d)) { Ok(Ok((b,_)))=>sz.push(b.len()), Ok(Err(e))|Err(e)=>{say(serde_json::json!({"nest":name,"depth":depth,"error":e}));break} }
   ms=s.elapsed().as_millis(); if sz[sz.len()-1]>50_000_000||ms>3000 {break} }
  let grow=sz.len()<4||sz[2]>sz[1]*4||ms>500;
  if grow { say(serde_json::json!({"nest":name,"sizes":sz,"ms":ms as u64})); } }
 say(serde_json::json!({"nest":"done"})); }
