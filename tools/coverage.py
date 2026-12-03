"""Coverage report: how much ROM flow.py found as code, and which uncovered
regions still decode like code (candidates for missed entry points).

Usage: coverage.py FLOW_PREFIX TABLE.tsv  (e.g. build/umk3_l12.flow build/umk3_l12.table.tsv)
"""
import sys
import re, collections
# Rebuild coverage map from the listing
code=set(); lines=open(sys.argv[1] + ".asm").read().splitlines()
insn_re=re.compile(r"^([0-9A-F]{8}):   (?!DW )")
table={}
for l in open(sys.argv[2]):
    a,ln,fl,t=l.rstrip("\n").split("\t",3); table[int(a,16)]=(int(ln),t)
for l in lines:
    m=insn_re.match(l)
    if m:
        a=int(m.group(1),16)
        for w in range(a,a+table[a][0],16): code.add(w)
# uncovered regions: linear-sweep them and measure invalid-opcode rate + RETS density
B=0xFF800000; E=0xFFFFFC00
regions=[]; a=B
while a<E:
    if a in code: a+=16; continue
    s=a
    while a<E and a not in code: a+=16
    regions.append((s,a))
tot=collections.Counter()
codey=[]
for s,e in regions:
    n=(e-s)//16
    if n<32: tot["small"]+=n; continue
    p=s; bad=0; cnt=0; rets=0
    while p<e:
        ln,t=table[p]; cnt+=1
        if t.startswith("DW"): bad+=1
        if t.startswith(("RETS","EXGPC  B6","EXGPC  A7")): rets+=1
        p+=ln
    rate=bad/cnt
    bucket="codey(<5% invalid)" if rate<0.05 else ("mixed(5-25%)" if rate<0.25 else "data(>=25%)")
    tot[bucket]+=n
    if rate<0.05: codey.append((n,s,e,rate,rets))
total=(E-B)//16
print("covered words", len(code), f"{100*len(code)/total:.1f}%")
for k,v in tot.items(): print(f"{k:22s} {v:7d} words {100*v/total:5.1f}%")
codey.sort(reverse=True)
print("largest code-looking uncovered regions:")
for n,s,e,r,rets in codey[:10]: print(f"  {s:08X}-{e:08X} {n:6d} words  invalid {100*r:.1f}%  returns {rets}")
