import sys
import os
R=os.path.abspath(os.path.join(os.path.dirname(__file__),"../../crates"))
F=[l.split() for l in """ansi ansi-fmt AnsiDoc
asciidoc asciidoc AsciiDoc
bbcode bbcode-fmt BbcodeDoc
commonmark commonmark-fmt CmDoc
creole creole CreoleDoc
djot djot-fmt DjotDoc
docbook docbook-fmt DocBookDoc
dokuwiki dokuwiki DokuwikiDoc
endnotexml endnotexml-fmt EndNoteDoc
fb2 fb2-fmt FictionBook
fountain fountain-fmt FountainDoc
haddock haddock-fmt HaddockDoc
html html-fmt HtmlDoc
jats jats-fmt JatsDoc
jira jira-fmt JiraDoc
latex latex-fmt LatexDoc
man man-fmt ManDoc
markua markua MarkuaDoc
mediawiki mediawiki-fmt MediawikiDoc
multimarkdown multimarkdown-fmt MmdDoc
muse muse-fmt MuseDoc
opml opml-fmt OpmlDoc
org org-fmt OrgDoc
pod pod-fmt PodDoc
rst rst-fmt RstDoc<'static>
rtf rtf-fmt RtfDoc
t2t t2t T2tDoc
tei tei-fmt TeiDoc
texinfo texinfo TexinfoDoc
textile textile-fmt TextileDoc
tikiwiki tikiwiki TikiwikiDoc
twiki twiki TwikiDoc
typst typst-fmt TypstDoc
vimwiki vimwiki-fmt VimwikiDoc
xwiki xwiki XwikiDoc
zimwiki zimwiki ZimwikiDoc
csv csv-fmt CsvDoc
tsv tsv-fmt TsvDoc
ris ris RisDoc
native native NativeDoc""".splitlines()]
import os
if os.environ.get("ONLY"): F=[x for x in F if x[0] in os.environ["ONLY"].split(",")]
noev=set(); nores={"commonmark"}
import os
c='''[package]
name="probe"
version="0.0.0"
edition="2024"
[workspace]
[profile.release]
opt-level=1
debug=1
panic="unwind"
codegen-units=16
incremental=true
[dependencies]
serde_json="1"
rescribe-core={path="%s/rescribe-core"}
rescribe-format-api={path="%s/formats/rescribe-format-api"}
rescribe-fmt-pandoc-json={path="%s/bridges/rescribe-fmt-pandoc-json"}
rescribe-read-commonmark={path="%s/readers/rescribe-read-commonmark"}
'''%(R,R,R,R)
rs=""
for n,d,t in F:
    x='' if n in nores else ',features=["rescribe"]'
    if n=="commonmark": x=',features=["extensions"]'
    c+=f'{d}={{path="{R}/formats/{d}"{x}}}\n'
    cr=d.replace("-","_")
    p=f"::{cr}::{t}"
    rs+=f'''fmt!(m_{n}, "{n}", {p}, {"noev" if n in noev else "ev"}, |s: &str| {"rescribe_read_commonmark" if n in nores else "::"+cr+"::rescribe"}::parse(s).map(|r| r.value).map_err(|e| e.to_string()), {"|_| Err(String::new())" if n in nores else "|d| ::"+cr+"::rescribe::emit(d).map(|r| (r.value,r.warnings.len())).map_err(|e| e.to_string())"});\n'''
rs+="pub fn get(n:&str)->Option<Fmt>{match n {"+"".join(f'"{n}"=>Some(m_{n}::fmt()),' for n,_,_ in F)+"_=>None}}\n"
if not any(f[0]=="commonmark" for f in F): c="\n".join(l for l in c.split("\n") if not l.startswith("rescribe-read-commonmark"))
open("Cargo.toml","w").write(c); open("src/formats.rs","w").write(rs)
if not os.environ.get("ONLY"): open("formats.txt","w").write("\n".join(f"{n} {d}" for n,d,_ in F))
