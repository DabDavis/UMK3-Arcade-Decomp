#!/usr/bin/env python3
"""cpu_react table (FFB2BF20): per handler, the characters and opponent actions it answers.
Usage: python3 -I tools/cpu_react.py build/umk3_l12_prog.bin
char -> long per action >> 8 -> long per action & FFh; a list ends where the next one starts."""
import struct, collections
rom=open(__import__('sys').argv[1],'rb').read()
def L(a): return struct.unpack_from('<I',rom,(a-0xFF800000)//8)[0]
use=collections.defaultdict(set); chs=collections.defaultdict(set)
for ch in range(0x1A):
    t=L(0xFFB2BF20+32*ch)
    if not (0xFF800000<=t<0xFFC00000): continue
    gs=[(hi,L(t+32*hi)) for hi in range(8)]
    gs=[(hi,g) for hi,g in gs if 0xFF800000<=g<0xFFC00000]
    starts=sorted(g for hi,g in gs)
    for hi,g in gs:
        nxt=[s for s in starts if s>g]
        n=(nxt[0]-g)//32 if nxt else 0x40
        n=min(n,0x40)
        for lo in range(n):
            h=L(g+32*lo)
            if h==0: continue
            if not (0xFF800000<=h<0xFFC00000): break
            use[h].add((hi<<8)|lo); chs[h].add(ch)
for h in sorted(use):
    c=sorted(chs[h]); cs='all' if len(c)>=19 else ' '.join('%X'%x for x in c)
    print('%08X %-6s %s'%(h,cs,' '.join('%X'%a for a in sorted(use[h]))))
