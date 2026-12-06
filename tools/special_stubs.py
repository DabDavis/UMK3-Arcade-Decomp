#!/usr/bin/env python3
"""Special-move handlers from make specials: decode each build/specials/*.moves stub
(MOVK/MOVI/CLR A0, then JR to FF9D74A0 / FF9D79C0 / FF9D8100 = move_dispatch_1 / 2 / 3) to its table entry.
Run from the repo root after make specials and make build/umk3_l12.flow.asm: python3 -I tools/special_stubs.py
Optional build/tmp/move_actions.txt (per-move actions; see HANDOFF session 41b) adds the actions."""
import re,struct,glob,os,collections
asm={};order=[]
for l in open('build/umk3_l12.flow.asm'):
    m=re.match(r'([0-9A-F]{8}):\s+(.*)',l)
    if m: asm[m.group(1)]=m.group(2); order.append(m.group(1))
pos={a:i for i,a in enumerate(order)}
r=open('build/umk3_l12_prog.bin','rb').read()
L=lambda a: struct.unpack_from('<I',r,(a-0xFF800000)//8)[0]
syms={}
for l in open('symbols.txt'):
    p=l.split()
    if len(p)>1 and re.match(r'^[0-9A-F]{8}$',p[0]): syms[p[0]]=p[1]
cn="kano sonya jax nightwolf subzero stryker sindel sektor cyrax kunglao kabal sheeva shang liukang smoke kitana jade mileena scorpion reptile ermac".split()
tabs={'FF9D79C0':(0xFFA4E590,2),'move_dispatch_2':(0xFFA4E590,2),'FF9D8100':(0xFFA9C5A0,3),'move_dispatch_3':(0xFFA9C5A0,3),'FF9D74A0':(0xFFABF840,1),'move_dispatch_1':(0xFFABF840,1)}
acts={}
import os.path
for l in (open('build/tmp/move_actions.txt') if os.path.exists('build/tmp/move_actions.txt') else []):
    p=l.split(None,2); acts[p[0]]=p[2][22:].split()
out=collections.defaultdict(list)
for m in sorted(glob.glob('build/specials/??_??.moves')):
    n=os.path.basename(m)[:-6]
    p=open(m).read().split(); stub=p[1]; inp=' '.join(p[2:])
    i=pos.get(stub)
    if i is None: continue
    if 'match_input_seq' in asm[order[i+3]]:
        # inline check: the move starts at the A7 stub it loads (MOVI trc_/ptr_X,A7)
        for j in range(i+4,i+30):
            mm=re.match(r'MOVI\s+(?:trc|ptr)_([0-9A-F]{8}),A7',asm[order[j]])
            if mm and mm.group(1) in pos: i=pos[mm.group(1)]; break
        else: continue
    a0=asm[order[i]]; nx=asm[order[i+1]]
    mm=re.match(r'(MOVK|MOVI)\s+([0-9A-F]+)h,A0',a0)
    if a0.startswith('CLR    A0'): idx=0
    elif mm: idx=int(mm.group(2),16)
    else: continue
    t=None
    for k,v in tabs.items():
        if k in nx: t=v
    if not t and 'NOP' in nx:
        nx=asm[order[i+2]]
        for k,v in tabs.items():
            if k in nx: t=v
    if not t: continue
    h='%08X'%L(t[0]+32*idx)
    out[h].append((t[1],idx,cn[int(n[:2],16)],inp,' '.join(acts.get(n,[])[:2])))
for h,v in sorted(out.items()):
    print(h, syms.get(h,'-'), v)
