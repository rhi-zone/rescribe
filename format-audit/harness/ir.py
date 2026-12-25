import sys,json,subprocess,collections,os
S,seed=sys.argv[1:3]
for f in sys.argv[3:]:
    r=subprocess.run([f"{S}/vtarget/release/probe-{f}",f,"ir"],capture_output=True,text=True)
    C=collections.OrderedDict(); tot={}; uns=[]
    for l in r.stdout.splitlines():
        if not l.startswith("{"): continue
        j=json.loads(l)
        if "total" in j: tot=j
        elif j.get("unsupported"): uns.append(j["shape"])
        else: C.setdefault((j["kind"],j["shape"]),[]).append(j)
    total=tot.get("total",f"DID NOT FINISH (exit {r.returncode})")
    o=[f"# {f}: text that looks like markup, written from the IR and read back",f"cases {total}; changed with a warning, not counted: {tot.get('warned','?')}; shapes not held even for plain text: {', '.join(uns) or 'none'}",""]
    n=0
    for (k,s),v in C.items():
        n+=len(v); o.append(f"## {k}: {s}: {len(v)}")
        for j in v[:14]: o.append(f"- {j['x']!r} written {j.get('out','')[:140]!r} read back {j['got'][:140]!r}")
        o.append("")
    d=f"{S}/out-{seed}/{f}"; os.makedirs(d,exist_ok=True); open(f"{d}/{f}-ir.md","w").write("\n".join(o))
    print(f"{f:11} FAIL {n} of {total}, warned {tot.get('warned','?')}, not held: {len(uns)} | "+", ".join(f"{k[0]}/{k[1]} {len(v)}" for k,v in C.items())[:300])
