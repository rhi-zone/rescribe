"""check.py <seed> <outdir> [formats...]: black-box checks of every format crate. Writes outdir/<fmt>.md, summary.tsv"""
import sys,os,re,json,random,subprocess,hashlib,shutil,collections
from concurrent.futures import ThreadPoolExecutor
seed=sys.argv[1]; OUT=os.path.abspath(sys.argv[2]); H=os.path.dirname(os.path.abspath(__file__)); BIN=os.environ.get("PROBE",H+"/target/release/probe")
R=os.path.abspath(H+"/../.."); ALL=dict(l.split() for l in open(H+"/formats.txt")); fmts=sys.argv[3:] or list(ALL)
PAN=set("creole djot docbook dokuwiki endnotexml fb2 haddock html jats jira latex man mediawiki muse opml org pod rst rtf t2t textile tikiwiki twiki typst vimwiki commonmark multimarkdown".split())
PN={"multimarkdown":"markdown_mmd"}
os.makedirs(OUT,exist_ok=True)
SENT=re.compile(r"zq[a-z]{4}")
def sentword(i):
    s=""; 
    for _ in range(4): s+=chr(97+i%26); i//=26
    return "zq"+s
def contents(j,acc):
    if isinstance(j,dict):
        for k,v in j.items():
            if k in("content","text") and isinstance(v,str): acc.append(v)
            else: contents(v,acc)
    elif isinstance(j,list):
        for v in j: contents(v,acc)
def sentinel(txt,words,n,xml=False):
    def f(m):
        pre=txt[max(0,m.start()-2):m.start()]
        if pre[-1:] in ("<","\\","@","%") or pre=="</" or re.search(r"(^|\n)(=|\.|\.\. |:|#\+?)$",txt[max(0,m.start()-4):m.start()]) or (xml and txt.rfind("<",0,m.start())>txt.rfind(">",0,m.start())): return m.group(0)
        if m.group(0) in words:
            n[0]+=1; return sentword(n[0])
        return m.group(0)
    return re.sub(r"[A-Za-z]{3,}",f,txt)
def corpus(fmt,rng):
    d=f"{R}/fixtures/{fmt}"; out=[]; n=[rng.randrange(100000)]
    for name in sorted(os.listdir(d)):
        p=f"{d}/{name}"
        if not os.path.isdir(p): continue
        i=[x for x in os.listdir(p) if x.startswith("input.")]
        if not i: continue
        b=open(f"{p}/{i[0]}","rb").read()
        if len(b)>20000: continue
        try: t=b.decode()
        except UnicodeDecodeError: out.append((name,b,None)); continue
        w=[]
        try: contents(json.load(open(p+"/expected.json")),w)
        except Exception: pass
        words=set(re.findall(r"[A-Za-z]{3,}"," ".join(w)))
        out.append((name,t,sentinel(t,words,n,fmt in XML)))
    return out
XML={"docbook","jats","tei","fb2","opml","endnotexml","html"}
def mutants(fmt,cs,rng):
    T=[(n,s) for n,_,s in cs if s is not None and SENT.search(s)]; m=[]
    for n,s in T: m.append((f"fx-{n}",s))
    for n,b,s in cs:
        if s is None: m.append((f"raw-{n}",b))
    if not T: return m
    k=min(len(T),40)
    for n,s in rng.sample(T,k):
        one=re.sub(r"\n+","",s) if fmt in("bbcode",) else None
        if one and one!=s: m.append((f"oneline-{n}",one))
        m.append((f"crlf-{n}",s.replace("\n","\r\n")))
        m.append((f"noeol-{n}",s.rstrip("\n")))
        ws=SENT.findall(s); w=rng.choice(ws); u=rng.choice(["İé","ẞß","日本語","👩‍👩‍👧","e\u0301","\u00a0x"])
        m.append((f"uni-{n}",s.replace(w,u+w+u,1)))
        i=rng.randrange(max(1,len(s))); m.append((f"trunc-{n}",s[:i]))
        L=list(s); 
        for _ in range(3): L[rng.randrange(len(L))]=rng.choice("[]{}()<>*_/=|!\\#-+:;`'\"~^&%$@\n\t 0İ\0")
        m.append((f"garble-{n}","".join(L)))
    if fmt not in XML and fmt not in("rtf","latex"):
        for _ in range(60):
            (a,x),(b,y)=rng.sample(T,2) if len(T)>1 else (T[0],T[0])
            y2=SENT.sub(lambda q:"zq"+q.group(0)[2:][::-1],y)
            m.append((f"seq-{a}+{b}",x.rstrip("\n")+"\n\n"+y2)); w=rng.choice(SENT.findall(x)); 
            if "\n" not in y2.strip(): m.append((f"nest-{b}-in-{a}",x.replace(w,w+" "+y2.strip()+" "+w[::-1],1)))
    elif fmt in XML:
        for _ in range(60):
            (a,x),(b,y)=rng.sample(T,2) if len(T)>1 else (T[0],T[0])
            q=re.findall(r"<(\w+)[^<>/]*>[^<>]*zq[a-z]{4}[^<>]*</\1>",y); f=re.search(r"<(\w+)[^<>/]*>[^<>]*zq[a-z]{4}[^<>]*</\1>",y)
            if f:
                w=rng.choice(SENT.findall(x)); fr=SENT.sub(lambda q:"zq"+q.group(0)[2:][::-1],f.group(0)); m.append((f"nest-{b}-in-{a}",x.replace(w,w+" "+fr+" "+w[::-1],1)))
    return m
def deep(fmt,cs):
    toks=collections.Counter()
    for _,s,_ in cs:
        if isinstance(s,str):
            for t in re.findall(r"\[/?\w+[^\]\n]{0,20}\]|</?\w+[^>\n]{0,20}>|\\\w+\{?|@\w+\{|[^\w\s]{1,6} ?|\{\w+[^}\n]{0,12}\}",s): toks[t]+=1
    out=[]
    for i,(t,_) in enumerate(toks.most_common(20)):
        N=max(1,20000//len(t)); out.append((f"rep{i}",t*N)); out.append((f"repw{i}",(t+"a ")*(N//3+1)))
        if i<6: out.append((f"lines{i}","".join((t*k)+" a\n" for k in range(1,150)))); out.append((f"indent{i}","".join(" "*k+t.strip()+" a\n" for k in range(1,300))))
    return out
def run(fmt,files):
    res={}; todo=list(files); 
    while todo:
        p=subprocess.Popen([BIN,fmt,"check"],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL)
        o,_=p.communicate("\n".join(todo).encode()); cur=None; st=""
        for l in o.decode("utf8","replace").split("\n"):
            if l.startswith("@file "): cur=l[6:]; st="start"
            elif l.startswith("@"): st=l[1:]
            elif l.startswith("{"): j=json.loads(l); res[j["file"]]=j; cur=None
        if cur is None: break
        res[cur]={"file":cur,"errors":[("TIMEOUT (>2.5s)" if p.returncode==99 else f"ABORT (stack overflow/signal {p.returncode})")+f" in {st}"]}
        todo=todo[todo.index(cur)+1:]
    return res
NOSPAN=re.compile(r"Span \{ start: (\d+), end: (\d+) \}")
def merge(evs):
    out=[]; idx={}
    for e in evs:
        h=re.match(r'^Text(Appended)? \{ node: NodeId\((\d+)\).*?content: "(.*)"(?:, span: Span \{[^}]*\})? \}$',e)
        if h:
            if h.group(1): idx.setdefault(h.group(2),[""])[0]+=h.group(3)
            else: idx[h.group(2)]=[h.group(3)]
            continue
        e=NOSPAN.sub("S",e); m=re.match(r'^(Text)\b[^"]*"((?:[^"\\]|\\.)*)"[^"]*$',e)
        if m and out and isinstance(out[-1],list): out[-1][0]+=m.group(2)
        elif m: out.append([m.group(2)])
        else: out.append(e)
    out+=[k+v[0] for k,v in sorted(idx.items())]
    return [("T:"+x[0]) if isinstance(x,list) else x for x in out]
def skel(j):
    """pandoc JSON -> (words, structural outline)"""
    W=[];S=[]
    def go(x):
        if isinstance(x,list):
            for y in x: go(y)
        elif isinstance(x,dict):
            t=x.get("t"); c=x.get("c")
            if t is None:
                for y in x.values(): go(y)
                return
            if t=="Str": W.append(c); return
            if t in("Space","SoftBreak"): W.append(" "); return
            if t=="LineBreak": W.append(" "); S.append("LineBreak"); return
            if t in("Code","CodeBlock","Math","RawInline","RawBlock"): W.append(" "+c[1]+" "); S.append(t); return
            if t in("Div","Span"): go(c[1]); return
            if t in("Plain","Para"): t="Para"; W.append(" ")
            if t.startswith("Align") or t.startswith("Col") or t in("Decimal","Period","DefaultStyle","DefaultDelim","OneParen","TwoParens","LowerAlpha","UpperAlpha","LowerRoman","UpperRoman","Example","NormalCitation"): return
            S.append(t+(str(c[0]) if t=="Header" else "")+"(")
            if t in("Link","Image"): go(c[1]); S.append("url="+c[2][0])
            elif t=="Header": go(c[2]); W.append(" ")
            elif c is not None: go(c)
            S.append(")")
    try: go(j["blocks"])
    except Exception as e: return "",["?"+repr(e)]
    return " ".join("".join(W).split()),S
def pandoc(fmt,path):
    try: r=subprocess.run(["pandoc","-f",PN.get(fmt,fmt),"-t","json",path],capture_output=True,timeout=10)
    except subprocess.TimeoutExpired: return None
    return json.loads(r.stdout) if r.returncode==0 else None
def one(fmt,pool,scalepool):
    rng=random.Random(f"{seed}{fmt}"); cs=corpus(fmt,rng); d=f"{OUT}/in/{fmt}"; shutil.rmtree(d,ignore_errors=True); os.makedirs(d+"/deep")
    ext=".txt"; files=[]; src={}
    for i,(n,t) in enumerate(mutants(fmt,cs,rng)):
        p=f"{d}/{i:03}-{re.sub(r'[^A-Za-z0-9_.+-]','_',n)}{ext}"; b=t if isinstance(t,bytes) else t.encode(); open(p,"wb").write(b); files.append(p); src[p]=b.decode("utf8","replace")
    dp=[]
    for n,t in deep(fmt,cs):
        p=f"{d}/deep/{n}.txt"; open(p,"w").write(t); dp.append(p); src[p]=t
    k=6; parts=[files[i::k] for i in range(k)]+[dp[i::4] for i in range(4)]
    res={}
    for r in pool.map(lambda x:run(fmt,x),[x for x in parts if x]): res.update(r)
    F=collections.defaultdict(list); tot=collections.Counter()
    def add(cat,p,msg): F[cat].append((len(src[p]),p,msg))
    for p,j in res.items():
        for e in j["errors"]: add("crash",p,e)
        s=src[p]
        if "/deep/" in p:
            if j.get("parse_ms",0)>400: add("slow",p,f"parse took {j['parse_ms']}ms on {len(s)//1000}KB")
            continue
        if "ast" not in j: continue
        ast=j["ast"]; sw=set(SENT.findall(s)); base=os.path.basename(p)
        lossy=not re.search(r"-(garble|trunc|raw)-",base)
        if lossy:
            for cat,txt in(("text-lost:parse",ast),("text-lost:emit",j["emit"]),("text-lost:events"," ".join(j["events"]) if "events" in j else None),("text-lost:writer",j.get("writer"))):
                if txt is None: continue
                have=set(SENT.findall(txt)); 
                if cat!="text-lost:parse": 
                    lost=(sw&set(SENT.findall(ast)))-have
                else: lost=sw-have
                if lost: add(cat,p,"lost: "+" ".join(sorted(lost)[:6]))
        a1=NOSPAN.sub("S",ast); a2=NOSPAN.sub("S",j.get("ast2",""))
        if "ast2" in j and a1!=a2:
            i=next((i for i,(x,y) in enumerate(zip(a1,a2)) if x!=y),min(len(a1),len(a2))); add("roundtrip",p,f"parse(emit(x)) != x; emitted {j['emit'][:160]!r}; first diff: …{a1[max(0,i-50):i+70]!r} vs …{a2[max(0,i-50):i+70]!r}")
        sp=[(int(a),int(b)) for a,b in NOSPAN.findall(ast)]; tot["spans"]+=len(sp); tot["empty"]+=sum(1 for a,b in sp if a==b)
        B=len(s.encode())
        if "\ufffd" not in s:
            bad=[x for x in sp if x[1]>B or x[0]>x[1]]
            if bad: add("span-bounds",p,f"spans outside input (len {B}): {bad[:3]}")
        if "events" in j:
            ev=merge(j["events"])
            for c,st in j["stream"].items():
                if merge(st)!=ev:
                    x=merge(st); i=next((i for i,(q,r) in enumerate(zip(ev,x)) if q!=r),min(len(ev),len(x))); add("stream!=events",p,f"chunk={c if len(c)<5 else 'whole'} event {i}: events()={ev[i:i+2]} streaming={x[i:i+2]}"); break
        else:
            x=[merge(v) for v in j["stream"].values()]
            if any(q!=x[0] for q in x): add("stream!=events",p,"StreamingParser output depends on chunk size")
        if "writer" in j and lossy and j["writer"].strip()!=j["emit"].strip(): 
            q,r=j["emit"],j["writer"]; i=next((i for i,(x,y) in enumerate(zip(q,r)) if x!=y),min(len(q),len(r))); add("writer!=emit",p,f"at {i}: emit={q[max(0,i-20):i+50]!r} writer={r[max(0,i-20):i+50]!r}")
    if fmt in PAN:
        ps=[p for p in files if p in res and "pandoc" in res[p] and re.search(r"-(fx|seq|nest|oneline)-",os.path.basename(p))]
        for p,pj in zip(ps,pool.map(lambda p:pandoc(fmt,p),ps)):
            if pj is None: continue
            try: w2,s2=skel(json.loads(res[p]["pandoc"]))
            except Exception: continue
            w1,s1=skel(pj); tot["pan"]+=1
            if w1!=w2: add("pandoc-text",p,f"pandoc={w1[:200]!r} ours={w2[:200]!r}")
            elif s1!=s2: add("pandoc-structure",p,f"pandoc={' '.join(s1)[:260]} ours={' '.join(s2)[:260]}")
    # scaling: a clean ~1-4KB document repeated to N and 4N
    good=[s for n,s,_ in cs if isinstance(s,str) and not re.match(r"adv|path|err|malform",n) and len(s)<3000]
    if fmt in XML or fmt in("rtf","latex"):
        big=max(good,key=len) if good else ""; m=re.search(r"zq",big); wrap=None
        t=next((s for s in sorted(good,key=len) if re.search(r"<(p|para|outline|record)\b[^>]*>[^<]+</\1>",s)),big)
        g=re.search(r"<(p|para|record)\b[^>]*>[^<]+</\1>",t)
        if fmt=="rtf": unit=r"{\pard Hello \b bold\b0  world and more text here\par}"+"\n"; pre="{\\rtf1\\ansi\\deff0 "; post="}"
        elif fmt=="latex": unit="Hello \\textbf{bold} world.\n\n"; pre="\\documentclass{article}\\begin{document}\n"; post="\\end{document}\n"
        elif g: unit=g.group(0)+"\n"; pre=t[:g.start()]; post=t[g.end():]
        elif fmt=="opml": unit='<outline text="hello world"/>\n'; pre='<?xml version="1.0"?><opml version="2.0"><head><title>x</title></head><body>'; post="</body></opml>"
        elif fmt=="endnotexml": unit="<record><rec-number>1</rec-number><titles><title>Hello</title></titles></record>\n"; pre="<xml><records>"; post="</records></xml>"
        else: unit=None
        mk=(lambda n:pre+unit*(n//len(unit))+post) if unit else None
    else:
        body="\n\n".join(x.strip("\n") for x in good[:30])+"\n\n"; mk=lambda n:body*max(1,n//len(body))
    sc={}
    if mk:
        N=[200_000,800_000]
        for n in N: open(f"{d}/scale{n}","w").write(mk(n))
        def sr(a):
            api,n=a
            try: r=subprocess.run([BIN,fmt,"scale",f"{d}/scale{n}",api,"1"],capture_output=True,timeout=20)
            except subprocess.TimeoutExpired: return a,{"error":"timeout"}
            try: return a,json.loads(r.stdout.decode().strip().split("\n")[-1])
            except Exception: return a,{"error":"TIMEOUT >12s" if r.returncode==99 else f"crash {r.returncode}"}
        for a,v in scalepool.map(sr,[(x,n) for x in("parse","events","stream","write") for n in N]): sc[a]=v
    SL=[]
    for api in("parse","events","stream","write"):
        x,y=sc.get((api,200000)),sc.get((api,800000))
        if not x: continue
        if "error" in x or "error" in y: SL.append(f"FAIL {api}: {x.get('error')} at 200KB / {y.get('error')} at 800KB"); continue
        if api=="events" and not y["exists"]: SL.append("FAIL events: no events(&[u8]) at all; it needs an already-built document"); continue
        if y.get("ms",0)>300 and y["ms"]>9*max(1,x["ms"]): SL.append(f"FAIL {api}: super-linear time: {x['ms']}ms at 200KB, {y['ms']}ms at 800KB")
        if api=="events" and (y["first_peak"] or 0)>y["n"]*.5: SL.append(f"FAIL events: {y['first_peak']//1000}KB allocated before the first event (input {y['n']//1000}KB): it builds the document first")
        elif api=="events" and y["peak"]>y["n"]*.3 and y["peak"]>2.5*x["peak"]: SL.append(f"FAIL events: memory grows with input: {x['peak']//1000}KB -> {y['peak']//1000}KB")
        if api=="stream" and y["peak"]>150_000 and y["peak"]>2.5*x["peak"]: SL.append(f"FAIL StreamingParser: memory grows with input: {x['peak']//1000}KB -> {y['peak']//1000}KB")
        if api=="stream" and y["before_finish"]<y["count"]*.9: SL.append(f"FAIL StreamingParser: only {y['before_finish']}/{y['count']} events delivered before finish()")
        if api=="write" and y["before_finish"]<y["count"]*.9: SL.append(f"FAIL Writer: only {y['before_finish']}/{y['count']} bytes written before finish()")
        if api=="write" and y["peak"]>150_000 and y["peak"]>2.5*x["peak"]: SL.append(f"FAIL Writer: memory grows with input: {x['peak']//1000}KB -> {y['peak']//1000}KB")
    for x in SL: F["scale"].append((0,"",x))
    with open(f"{OUT}/{fmt}.md","w") as o:
        o.write(f"# {fmt} ({ALL[fmt]}) seed {seed}: {len(files)} inputs, {len(dp)} deep/repeated inputs\nspans: {tot['empty']}/{tot['spans']} empty (start==end)\npandoc compared: {tot['pan']}\n")
        for x in SL: o.write(x+"\n")
        for c in sorted(F):
            if c=="scale": continue
            v=sorted(F[c]); o.write(f"\n## {c}: {len(v)} inputs\n"); seen=collections.Counter(); shown=0
            for L,p,msg in v:
                key=re.sub(r"zq[a-z]{4}|\d+","",msg)[:70] if c in("crash","slow") else os.path.basename(p)
                if seen[key]>=2 or shown>=(14 if c!="crash" else 25): continue
                seen[key]+=1; shown+=1; s=src[p]
                o.write(f"- {msg}\n  input {os.path.basename(p)}: {(s if len(s)<350 else s[:200]+f'… ({len(s)} bytes)')!r}\n")
    row=[len(F[c]) for c in CATS]
    return fmt,row,len(files),tot,[x.split(":")[0].replace("FAIL ","") for x in SL]
CATS=["crash","slow","text-lost:parse","text-lost:emit","text-lost:events","text-lost:writer","roundtrip","stream!=events","writer!=emit","span-bounds","pandoc-text","pandoc-structure","scale"]
with ThreadPoolExecutor(14) as pool, ThreadPoolExecutor(3) as sp, ThreadPoolExecutor(6) as ex:
    rows=list(ex.map(lambda f:one(f,pool,sp),fmts))
with open(OUT+"/summary.tsv","w") as o:
    H2="fmt n crash slow tl:ast tl:emit tl:evt tl:wr rtrip st!=ev wr!=em spanOOB pan-txt pan-str scale span%empty pan-n".split()
    o.write("\t".join(H2)+"\n")
    for f,r,n,t,s in rows: o.write("\t".join(map(str,[f[:12],n]+r+[round(100*t["empty"]/max(1,t["spans"])),t["pan"]]))+"\t"+",".join(s)+"\n")
print(open(OUT+"/summary.tsv").read().expandtabs(9))
