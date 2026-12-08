//! Rewritten game functions (the umk3-rust repo's umk3-port crate):
//! `umk3 natcheck` runs each next to the ROM code and compares, `run
//! --native` runs them instead of it.
//!
//! natcheck: the interpreter runs the original from the function's entry to
//! its return, logging RAM writes (with the old word) and I/O register
//! reads, each tagged with the interrupt depth. Then the rewrite runs on the
//! entry state: RAM as it was (the log's old words), the registers saved at
//! entry, and the I/O reads the original made in order. Its registers, ST
//! and RAM writes must equal the original's; writes below the entry SP
//! (stack scratch) and words an interrupt wrote are not compared.

use crate::wolfunit::Wolf;
use crate::{Machine, Opts};
use std::collections::{HashMap, HashSet, VecDeque};
use std::process::ExitCode;
use tms34010::{Bus, Cpu};
use umk3_port::{Ctx, Func, Mem};

pub struct Natives {
    by_pc: HashMap<u32, &'static Func>,
    /// Cycles to charge per rewrite (UMK3_NATIVE_CYCLES file, written by
    /// natcheck with UMK3_NATIVE_CYCLES_OUT): what the original takes.
    cycles: HashMap<u32, u64>,
}

impl Natives {
    /// All rewrites, or (UMK3_NATIVE=name,name..) only those named;
    /// UMK3_NATIVE_SKIP=name,.. leaves some out.
    pub fn new() -> Self {
        let only: Option<HashSet<String>> = std::env::var("UMK3_NATIVE").ok().map(|v| v.split(',').map(String::from).collect());
        let skip: HashSet<String> = std::env::var("UMK3_NATIVE_SKIP").map_or(HashSet::new(), |v| v.split(',').map(String::from).collect());
        let by_pc = umk3_port::all()
            .into_iter()
            .filter(|f| only.as_ref().map_or(true, |o| o.contains(f.name)) && !skip.contains(f.name))
            .map(|f| (f.addr, f))
            .collect();
        let cycles = std::env::var("UMK3_NATIVE_CYCLES").map_or(HashMap::new(), |p| {
            std::fs::read_to_string(&p)
                .unwrap_or_else(|e| panic!("{p}: {e}"))
                .lines()
                .filter_map(|l| {
                    let v: Vec<&str> = l.split('\t').collect();
                    Some((u32::from_str_radix(v.get(1)?, 16).ok()?, v.get(2)?.parse().ok()?))
                })
                .collect()
        });
        Natives { by_pc, cycles }
    }
    pub fn cycles(&self, f: &Func) -> u64 {
        self.cycles.get(&f.addr).copied().unwrap_or(f.cycles as u64).max(1)
    }
    pub fn get(&self, pc: u32) -> Option<&'static Func> {
        self.by_pc.get(&pc).copied()
    }
    pub fn pcs(&self) -> impl Iterator<Item = u32> + '_ {
        self.by_pc.keys().copied()
    }
}

fn b_index(n: usize) -> usize {
    30 - n
}

fn ctx_regs(regs: &[i32; 31]) -> ([u32; 15], [u32; 15], u32) {
    let mut a = [0u32; 15];
    let mut b = [0u32; 15];
    for i in 0..15 {
        a[i] = regs[i] as u32;
        b[i] = regs[b_index(i)] as u32;
    }
    (a, b, regs[15] as u32)
}

const IO: std::ops::Range<u32> = 0xC000_0000..0xC000_0200;
fn is_ram(a: u32) -> bool {
    a.wrapping_sub(0x0100_0000) < 0x40_0000
}

/// The blitter's registers (and their mirror).
fn is_dma(a: u32) -> bool {
    (a & !0x0008_0000).wrapping_sub(0x01a0_0000) < 0x100
}

/// Memory of the running machine (run --native).
struct Live<'a> {
    cpu: &'a mut Cpu,
    bus: &'a mut Wolf,
}

impl Mem for Live<'_> {
    fn rd(&mut self, a: u32) -> u16 {
        if IO.contains(&a) {
            self.cpu.io_read(((a >> 4) & 0x1f) as usize)
        } else {
            if is_dma(a) {
                self.bus.blit_finish();
            }
            self.bus.read_word(a)
        }
    }
    fn wr(&mut self, a: u32, d: u16) {
        assert!(!IO.contains(&a), "rewrite wrote I/O register {a:08X}");
        self.bus.write_word(a, d)
    }
}

/// Run `f` in place of the ROM code at PC, then return like its RETS
/// (or go where it jumped), charging `cycles`.
pub fn call(f: &Func, cycles: u64, cpu: &mut Cpu, bus: &mut Wolf) {
    let (a, b, sp) = ctx_regs(&cpu.regs);
    let st = cpu.st;
    let (a, b, sp, st, jump) = {
        let mut mem = Live { cpu: &mut *cpu, bus: &mut *bus };
        let mut c = Ctx::new(a, b, sp, st, &mut mem);
        (f.run)(&mut c);
        (c.a, c.b, c.sp, c.st, c.jump)
    };
    for i in 0..15 {
        cpu.regs[i] = a[i] as i32;
        cpu.regs[b_index(i)] = b[i] as i32;
    }
    cpu.st = st;
    match jump {
        Some(pc) => {
            cpu.regs[15] = sp as i32;
            cpu.pc = pc;
        }
        None => {
            let ret = cpu.rlong(bus, sp);
            cpu.regs[15] = sp.wrapping_add(0x20) as i32;
            cpu.pc = ret;
        }
    }
    cpu.cycles += cycles;
}

/// A dry run at entry, to learn where the rewrite exits: live memory,
/// writes kept aside.
struct Probe<'a> {
    cpu: &'a mut Cpu,
    bus: &'a mut Wolf,
    w: HashMap<u32, u16>,
    hw_reads: u64,
}

impl Mem for Probe<'_> {
    fn rd(&mut self, a: u32) -> u16 {
        if is_dma(a) {
            // never busy: a wait for the blitter ends at once (kept out of
            // the original's read log: a dry run inside a checked call
            // would add a read the original did not make)
            if let Some(&v) = self.w.get(&a) {
                return v & 0x7fff;
            }
            let log = self.bus.hwlog.take();
            let v = self.bus.read_word(a);
            self.bus.hwlog = log;
            return v & 0x7fff;
        }
        if let Some(&v) = self.w.get(&a) {
            return v;
        }
        if IO.contains(&a) {
            let log = self.cpu.io_log.take();
            let v = self.cpu.io_read(((a >> 4) & 0x1f) as usize);
            self.cpu.io_log = log;
            return v;
        }
        if is_ram(a) || a >= 0xff80_0000 {
            self.bus.read_word(a)
        } else if (0x0140_0000..0x0148_0000).contains(&a) {
            // CMOS: no side effects (kept out of the original's read log)
            let log = self.bus.hwlog.take();
            let v = self.bus.read_word(a);
            self.bus.hwlog = log;
            v
        } else if (0x0180_0000..=0x0187_ffff).contains(&a) && (a >> 4) % 8 < 4 {
            // the input ports: what the original will read too (unless
            // the bot or an interrupt changes them first)
            self.bus.ports[((a >> 4) % 8) as usize]
        } else {
            self.hw_reads += 1;
            if self.hw_reads > 100_000 {
                std::panic::panic_any(ProbeGaveUp);
            }
            0xffff
        }
    }
    fn wr(&mut self, a: u32, d: u16) {
        self.w.insert(a, d);
    }
}

/// A dry run that polled hardware too long (its loop waits for a value the
/// probe does not give): the call is not checked.
struct ProbeGaveUp;

/// A check whose rewrite kept reading hardware after the original's reads
/// ran out (reported as bad, with the first errors).
struct CheckGaveUp;
const CHECK_MAX_ERRORS: usize = 64;

/// Where the rewrite leaves: (PC, SP) after its RETS or jump (None: the
/// dry run gave up).
fn probe_exit(f: &Func, cpu: &mut Cpu, bus: &mut Wolf) -> Option<(u32, u32)> {
    let (a, b, sp) = ctx_regs(&cpu.regs);
    let st = cpu.st;
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut mem = Probe { cpu: &mut *cpu, bus: &mut *bus, w: HashMap::new(), hw_reads: 0 };
        let mut c = Ctx::new(a, b, sp, st, &mut mem);
        (f.run)(&mut c);
        match c.jump {
            Some(pc) => (pc, c.sp),
            None => {
                let sp = c.sp;
                let ret = c.rl(sp);
                (ret, sp.wrapping_add(0x20))
            }
        }
    }));
    r.ok()
}

/// The entry state for a rewrite being checked.
struct CheckMem<'a> {
    bus: &'a mut Wolf,
    pre: &'a HashMap<u32, u16>,
    w: HashMap<u32, u16>,
    io: VecDeque<(u8, u16)>,
    /// The CPU's I/O registers after the original ran (the graphics
    /// state a rewritten graphics instruction reads; see rd).
    cpu_io: [u16; 32],
    /// The rewrite's I/O register writes.
    io_writes: Vec<(u8, u16)>,
    /// The original's hardware reads, to replay; the rewrite's hardware writes.
    hw_reads: VecDeque<(u32, u16)>,
    hw_writes: Vec<(u32, u16)>,
    err: Vec<String>,
}

impl Mem for CheckMem<'_> {
    fn rd(&mut self, a: u32) -> u16 {
        if let Some(&v) = self.w.get(&a) {
            return v;
        }
        if let Some(&v) = self.pre.get(&a) {
            return v;
        }
        if IO.contains(&a) {
            let n = ((a >> 4) & 0x1f) as u8;
            // CONTROL, CONVDP, PSIZE: the original's graphics instructions
            // (PIXBLT, FILL, ...) read them inside the CPU, unlogged; the
            // rewrites (umk3-port gsp.rs) read them as memory.
            if matches!(n, 0x0B | 0x14 | 0x15) && self.io.front().is_none_or(|&(m, _)| m != n) {
                return self.cpu_io[n as usize];
            }
            return match self.io.pop_front() {
                Some((m, v)) if m == n => v,
                other => {
                    self.err.push(format!("I/O read of reg {n} where the original read {other:?}"));
                    0
                }
            };
        }
        if is_ram(a) || a >= 0xff80_0000 {
            return self.bus.read_word(a);
        }
        match self.hw_reads.pop_front() {
            Some((b, v)) if b == a => v,
            other => {
                self.err.push(format!("hardware read {a:08X} where the original read {other:X?}"));
                if self.err.len() >= CHECK_MAX_ERRORS {
                    // a wait loop polling past the original's reads (0xffff
                    // reads as busy) never ends: stop instead of growing err
                    std::panic::panic_any(CheckGaveUp);
                }
                0xffff
            }
        }
    }
    fn wr(&mut self, a: u32, d: u16) {
        if is_ram(a) {
            self.w.insert(a, d);
        } else if IO.contains(&a) {
            self.io_writes.push((((a >> 4) & 0x1f) as u8, d));
        } else {
            self.hw_writes.push((a, d));
        }
    }
}

struct Pending {
    f: &'static Func,
    depth: usize,
    /// Where the rewrite exits (probe_exit); the original must get there.
    exit_pc: u32,
    exit_sp: u32,
    regs: [i32; 31],
    st: u32,
    wstart: usize,
    iostart: usize,
    hwstart: usize,
    cycles: u64,
    irq_cycles: u64,
    step: u64,
    irqs: u64,
}

#[derive(Default)]
struct Stat {
    calls: u64,
    bad: u64,
    /// Mismatches in calls an interrupt came into (it may have changed
    /// what the original read).
    bad_irq: u64,
    cycles: u64,
    lost: u64,
    /// Calls whose dry run gave up (polling hardware).
    unchecked: u64,
}

/// Compare the rewrite with the call just completed; the errors found.
/// `irq_in`: an interrupt came during the call (it keeps state in B
/// registers, so those are not compared). None: run again with the
/// original's reads, the rewrite left somewhere other than the dry run
/// (which read hardware, e.g. the beam position for random numbers, at
/// another time): the original went another way and only reached the
/// dry run's exit later, so nothing comparable (counted as lost).
fn verify(p: &Pending, cpu: &Cpu, bus: &mut Wolf, irq_in: bool) -> Option<Vec<String>> {
    let wlog = std::mem::take(&mut bus.wlog).unwrap();
    let iolog = cpu.io_log.as_ref().unwrap();
    let mut pre = HashMap::new();
    let mut body = HashSet::new();
    let mut irq = HashSet::new();
    for &(a, old, tag) in wlog[p.wstart..].iter().rev() {
        pre.insert(a, old);
        if tag as usize == p.depth {
            body.insert(a);
        } else if tag as usize > p.depth {
            irq.insert(a);
        }
    }
    let io = iolog[p.iostart..].iter().filter(|e| e.0 as usize == p.depth && e.1 & 0x80 == 0).map(|e| (e.1, e.2)).collect();
    let io_want: Vec<(u8, u16)> = iolog[p.iostart..].iter().filter(|e| e.0 as usize == p.depth && e.1 & 0x80 != 0).map(|e| (e.1 & 0x7f, e.2)).collect();
    let hwlog = bus.hwlog.take().unwrap();
    let hw = || hwlog[p.hwstart..].iter().filter(|e| e.3 as usize == p.depth);
    let hw_reads = hw().filter(|e| !e.0).map(|e| (e.1, e.2)).collect();
    let hw_want: Vec<(u32, u16)> = hw().filter(|e| e.0).map(|e| (e.1, e.2)).collect();
    let (a, b, sp) = ctx_regs(&p.regs);
    let mut mem = CheckMem { bus, pre: &pre, w: HashMap::new(), io, cpu_io: cpu.io, io_writes: vec![], hw_reads, hw_writes: vec![], err: vec![] };
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut c = Ctx::new(a, b, sp, p.st, &mut mem);
        (p.f.run)(&mut c);
        let to = match c.jump {
            Some(j) => j,
            None => {
                let sp = c.sp;
                c.rl(sp)
            }
        };
        (c.a, c.b, c.sp, c.st, c.jump, to)
    }));
    let (ca, cb, csp, cst, jump, to) = match r {
        Ok(v) => v,
        Err(e) if e.downcast_ref::<CheckGaveUp>().is_some() => {
            let mut err = std::mem::take(&mut mem.err);
            err.truncate(4);
            err.push(format!("gave up after {CHECK_MAX_ERRORS} errors (still reading hardware)"));
            bus.wlog = Some(wlog);
            bus.hwlog = Some(hwlog);
            return Some(err);
        }
        Err(e) => std::panic::resume_unwind(e),
    };
    let csp = if jump.is_some() { csp } else { csp.wrapping_add(0x20) };
    if to != p.exit_pc {
        bus.wlog = Some(wlog);
        bus.hwlog = Some(hwlog);
        return None;
    }
    let mut err = std::mem::take(&mut mem.err);
    if !mem.io.is_empty() {
        err.push(format!("original made {} more I/O reads", mem.io.len()));
    }
    if !mem.hw_reads.is_empty() {
        err.push(format!("original made {} more hardware reads", mem.hw_reads.len()));
    }
    if mem.io_writes != io_want {
        err.push(format!("I/O writes {:X?} want {:X?}", mem.io_writes, io_want));
    }
    if mem.hw_writes != hw_want {
        err.push(format!("hardware writes {:X?} want {:X?}", mem.hw_writes, hw_want));
    }
    let (oa, ob, osp) = ctx_regs(&cpu.regs);
    for i in 0..15 {
        if ca[i] != oa[i] {
            err.push(format!("A{i} {:08X} want {:08X}", ca[i], oa[i]));
        }
        if cb[i] != ob[i] && !irq_in {
            err.push(format!("B{i} {:08X} want {:08X}", cb[i], ob[i]));
        }
    }
    if csp != osp {
        err.push(format!("SP after {csp:08X} want {osp:08X}"));
    }
    if jump.map_or(false, |pc| pc != cpu.pc) {
        err.push(format!("exit {:08X} want {:08X}", jump.unwrap(), cpu.pc));
    }
    if cst != cpu.st {
        err.push(format!("ST {cst:08X} want {:08X}", cpu.st));
    }
    let scratch = |a: u32| a < p.exit_sp && a >= p.exit_sp.wrapping_sub(0x10_0000);
    let mut addrs: Vec<u32> = body.iter().chain(mem.w.keys()).copied().filter(|&a| !scratch(a) && !irq.contains(&a)).collect();
    addrs.sort_unstable();
    addrs.dedup();
    for a in addrs {
        let want = mem.bus.read_word(a);
        let got = mem.w.get(&a).or(pre.get(&a)).copied().unwrap_or(want);
        if got != want {
            err.push(format!("[{a:08X}] {got:04X} want {want:04X}"));
        }
    }
    bus.wlog = Some(wlog);
    bus.hwlog = Some(hwlog);
    Some(err)
}

pub fn natcheck(prog: &str, steps: u64, o: &Opts) -> ExitCode {
    let nat = Natives::new();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |i| {
        if i.payload().downcast_ref::<ProbeGaveUp>().is_none() && i.payload().downcast_ref::<CheckGaveUp>().is_none() {
            hook(i)
        }
    }));
    let mut m = Machine::new(prog, o);
    let mut pokes = crate::parse_pokes(o);
    m.bus.wlog = Some(vec![]);
    m.bus.hwlog = Some(vec![]);
    m.cpu.io_log = Some(vec![]);
    let show: u64 = std::env::var("UMK3_NATIVE_SHOW").map_or(3, |v| v.parse().unwrap());
    // a call still running after this many instructions is dropped (lost)
    let max_steps: u64 = std::env::var("UMK3_NATIVE_MAXSTEPS").map_or(2_000_000, |v| v.parse().unwrap());
    let mut irq: Vec<u32> = vec![];
    let mut irqs = 0u64;
    let mut irq_cycles = vec![0u64; 8];
    let mut pend: Vec<Pending> = vec![];
    let mut stats: HashMap<u32, Stat> = HashMap::new();
    for n in 0..steps {
        let k0 = m.cpu.interrupts;
        m.pre(o);
        crate::apply_pokes(&mut m, &mut pokes);
        if m.cpu.interrupts != k0 {
            // taken before this instruction: PC and ST pushed
            irq.push((m.cpu.regs[15] as u32).wrapping_add(0x40));
            irqs += 1;
        }
        let depth = irq.len();
        if let Some(f) = nat.get(m.cpu.pc) {
            match probe_exit(f, &mut m.cpu, &mut m.bus) {
                None => stats.entry(f.addr).or_default().unchecked += 1,
                Some((exit_pc, exit_sp)) => {
                if exit_pc == 0 && std::env::var_os("UMK3_NATIVE_LOST").is_some() {
                    let r = &m.cpu.regs;
                    println!("probe {} exit 0 at step {n} frame {}: a0 {:08X} a8 {:08X} a9 {:08X} a12 {:08X} a13 {:08X} sp {:08X} st {:08X}", f.name, m.frame.count, r[0], r[8], r[9], r[12], r[13], r[15], m.cpu.st);
                }
                pend.push(Pending {
                f,
                depth,
                exit_pc,
                exit_sp,
                regs: m.cpu.regs,
                st: m.cpu.st,
                wstart: m.bus.wlog.as_ref().unwrap().len(),
                iostart: m.cpu.io_log.as_ref().unwrap().len(),
                hwstart: m.bus.hwlog.as_ref().unwrap().len(),
                cycles: m.cpu.cycles,
                irq_cycles: irq_cycles[depth],
                step: n,
                irqs,
            })
                }
            }
        }
        m.bus.wtag = depth as u8;
        m.cpu.io_tag = depth as u8;
        let c0 = m.cpu.cycles;
        let k1 = m.cpu.interrupts;
        if let Err(f) = m.cpu.step(&mut m.bus) {
            println!("stopped after {n} instructions: {f:?}");
            return ExitCode::FAILURE;
        }
        let dc = m.cpu.cycles - c0;
        for d in 0..depth.min(8) {
            irq_cycles[d] += dc;
        }
        let sp = m.cpu.regs[15] as u32;
        while irq.last().is_some_and(|&s| sp >= s) {
            irq.pop();
        }
        if m.cpu.interrupts != k1 {
            // taken inside the instruction (POPST, EINT, an INTENB write):
            // the handler runs from the next step
            irq.push(sp.wrapping_add(0x40));
            irqs += 1;
        }
        while let Some(p) = pend.last() {
            if irq.len() == p.depth && m.cpu.pc == p.exit_pc && sp == p.exit_sp {
                let p = pend.pop().unwrap();
                let Some(err) = verify(&p, &m.cpu, &mut m.bus, irqs != p.irqs) else {
                    let s = stats.entry(p.f.addr).or_default();
                    s.lost += 1;
                    if s.lost <= show && std::env::var_os("UMK3_NATIVE_LOST").is_some() {
                        println!("lost {} from step {} frame {}: dry run exit {:08X}, went elsewhere", p.f.name, p.step, m.frame.count, p.exit_pc);
                    }
                    continue;
                };
                let s = stats.entry(p.f.addr).or_default();
                s.calls += 1;
                s.cycles += m.cpu.cycles - p.cycles - (irq_cycles[p.depth] - p.irq_cycles);
                if !err.is_empty() {
                    let irq_in = irqs != p.irqs;
                    if irq_in {
                        s.bad_irq += 1;
                    } else {
                        s.bad += 1;
                    }
                    if (if irq_in { s.bad_irq } else { s.bad }) <= show {
                        println!("{} {:08X} frame {} call {}{}: {}", p.f.name, p.f.addr, m.frame.count, s.calls, if irq_in { " (irq)" } else { "" }, err.join("; "));
                    }
                }
            } else if n - p.step > max_steps {
                // never returned (a process switch?): drop it
                let p = pend.pop().unwrap();
                let s = stats.entry(p.f.addr).or_default();
                s.lost += 1;
                if s.lost <= show && std::env::var_os("UMK3_NATIVE_LOST").is_some() {
                    println!("lost {} from step {} frame {}: exit {:08X} sp {:08X}", p.f.name, p.step, m.frame.count, p.exit_pc, p.exit_sp);
                }
            } else {
                break;
            }
        }
        if pend.is_empty() {
            m.bus.wlog.as_mut().unwrap().clear();
            m.bus.hwlog.as_mut().unwrap().clear();
            m.cpu.io_log.as_mut().unwrap().clear();
        }
    }
    let mut fs: Vec<&Func> = umk3_port::all();
    fs.sort_by_key(|f| f.addr);
    let mut total_bad = 0;
    let mut unrun = vec![];
    println!("{:<28} {:>9} {:>6} {:>6} {:>5} {:>7}", "function", "calls", "bad", "irq", "lost", "cycles");
    for f in fs {
        let s = stats.get(&f.addr);
        let (calls, bad, bad_irq, lost, cyc, unchecked) = s.map_or((0, 0, 0, 0, 0, 0), |s| (s.calls, s.bad, s.bad_irq, s.lost, s.cycles, s.unchecked));
        total_bad += bad;
        if calls == 0 && lost == 0 && unchecked == 0 {
            unrun.push(f.name);
            continue;
        }
        println!(
            "{:<28} {:>9} {:>6} {:>6} {:>5} {:>7}{}",
            f.name,
            calls,
            bad,
            bad_irq,
            lost,
            if calls > 0 { cyc / calls } else { 0 },
            if unchecked > 0 { format!("  ({unchecked} not checked)") } else { String::new() }
        );
    }
    if !unrun.is_empty() {
        println!("not called ({}): {}", unrun.len(), unrun.join(" "));
    }
    if let Ok(p) = std::env::var("UMK3_NATIVE_CYCLES_OUT") {
        let mut out = String::new();
        for f in umk3_port::all() {
            if let Some(s) = stats.get(&f.addr).filter(|s| s.calls > 0) {
                out += &format!("{}\t{:08X}\t{}\n", f.name, f.addr, s.cycles / s.calls);
            }
        }
        std::fs::write(&p, out).unwrap_or_else(|e| panic!("{p}: {e}"));
    }
    println!("ran {steps} instructions, frame {}", m.frame.count);
    if total_bad == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// UMK3_RENDERCHECK: at each frame_task entry, umk3_port::native::frame on
/// a copy of RAM gives the frame's blits; they are compared (as a multiset)
/// with the blits the board then starts before the next frame_task.
#[derive(Default)]
pub struct RenderCheck {
    expected: Option<(u64, Vec<[u16; 18]>)>,
    frames: u64,
    same: u64,
    missing: u64,
    extra: u64,
    blits: u64,
    errors: HashMap<u32, u64>,
    shown: u32,
    /// RAM after the native frame_task, compared at frame_task's return.
    after: Option<Vec<u16>>,
    ram_frames: u64,
    ram_same: u64,
    ram_shown: u32,
    /// VRAM drawn from the native blits only.
    vram: Option<Vec<u16>>,
    img_frames: u64,
    img_same: u64,
    img_diff: u64,
}

/// RAM copied, other reads from the bus, writes outside RAM dropped.
struct Snap<'a> {
    ram: Vec<u16>,
    bus: &'a mut Wolf,
}

impl Mem for Snap<'_> {
    fn rd(&mut self, a: u32) -> u16 {
        match a {
            0x0100_0000..=0x013F_FFFF => self.ram[((a - 0x0100_0000) >> 4) as usize],
            _ => self.bus.read_word(a),
        }
    }
    fn wr(&mut self, a: u32, d: u16) {
        if let 0x0100_0000..=0x013F_FFFF = a {
            self.ram[((a - 0x0100_0000) >> 4) as usize] = d;
        }
    }
}

impl RenderCheck {
    pub fn frame(&mut self, bus: &mut Wolf, frame: u64) {
        let got = bus.blit_log.replace(Vec::new()).unwrap_or_default();
        if let Some((f, exp)) = self.expected.take() {
            self.frames += 1;
            self.blits += exp.len() as u64;
            let mut g = got.clone();
            g.sort_unstable();
            let mut missing = vec![];
            for b in &exp {
                match g.binary_search(b) {
                    Ok(i) => {
                        g.remove(i);
                    }
                    Err(_) => missing.push(*b),
                }
            }
            self.missing += missing.len() as u64;
            self.extra += g.len() as u64;
            if missing.is_empty() && g.is_empty() {
                self.same += 1;
            } else if self.shown < 8 {
                self.shown += 1;
                println!("render frame {f}: expected {} got {}, missing {} extra {}", exp.len(), got.len(), missing.len(), g.len());
                for b in missing.iter().take(3) {
                    println!("  missing {b:04X?}");
                }
                for b in g.iter().take(3) {
                    println!("  extra   {b:04X?}");
                }
            }
        }
        let mut regs = bus.dma;
        let mut snap = Snap { ram: bus.ram.clone(), bus };
        let r = umk3_port::native::frame::frame(&mut snap, &mut regs, 0).map(|(blits, _tags)| blits);
        self.after = Some(snap.ram);
        match r {
            Ok(v) => {
                // Compare the previous frames' drawing first (the board's DMA has finished it by now).
                let vr = self.vram.get_or_insert_with(|| snap.bus.vram.clone());
                // The page on screen: the one the frame does not draw into.
                let back = snap.bus.ram[((0x0105_D7D0u32 - 0x0100_0000) >> 4) as usize] as usize & 0x1FF;
                let front = if back >= 0x100 { 0 } else { 0x100 };
                let span = front * 512..(front + 254) * 512;
                let d = vr[span.clone()].iter().zip(&snap.bus.vram[span]).filter(|(a, b)| a != b).count() as u64;
                if std::env::var("UMK3_RENDERDUMP").ok().and_then(|v| v.parse::<u64>().ok()) == Some(frame) {
                    for (name, img) in [("native", &*vr), ("board", &snap.bus.vram)] {
                        let mut out = format!("P6 512 1024 255\n").into_bytes();
                        for (i, &p) in img.iter().enumerate().take(512 * 1024) {
                            let o = vr[i] != snap.bus.vram[i];
                            let v = (p & 0xFF) as u8;
                            out.extend_from_slice(&[v, if o { 0 } else { v }, (p >> 8) as u8]);
                        }
                        std::fs::write(format!("build/tmp/rs/rd_{name}.ppm"), out).unwrap();
                    }
                    println!("render frame {frame}: dumped, {d} pixels differ");
                }
                self.img_frames += 1;
                self.img_diff += d;
                if d == 0 {
                    self.img_same += 1;
                }
                let r = |a: u32| snap.bus.ram[((a - 0x0100_0000) >> 4) as usize] as u32;
                if r(umk3_port::native::frame::ERASE_ON) != 0 {
                    umk3_port::native::frame::erase_page(vr, r(0x0105_D7C0) | r(0x0105_D7D0) << 16);
                }
                for b in &v {
                    umk3_port::native::draw::execute(b, &snap.bus.gfx, vr);
                }
                self.expected = Some((frame, v))
            }
            Err(pc) => {
                let n = self.errors.entry(pc).or_default();
                if *n == 0 {
                    println!("render frame {frame}: no rewrite at {pc:08X}");
                }
                *n += 1;
            }
        }
    }

    /// At frame_task's return (FF81E5E0): RAM against the native run's.
    pub fn returned(&mut self, bus: &Wolf, frame: u64) {
        let Some(a) = self.after.take() else { return };
        self.ram_frames += 1;
        let d: Vec<usize> = (0..a.len()).filter(|&i| a[i] != bus.ram[i] && !(0xF_0000..0x10_0000).contains(&(i * 16)) && !(0x1_0000..0x1_F700).contains(&(i * 16))).collect();
        if d.is_empty() {
            self.ram_same += 1;
        } else if self.ram_shown < 8 {
            self.ram_shown += 1;
            let s: Vec<String> = d.iter().take(12).map(|&i| format!("{:08X} {:04X} want {:04X}", 0x0100_0000 + i * 16, a[i], bus.ram[i])).collect();
            println!("render frame {frame}: RAM {} words differ: {}", d.len(), s.join("; "));
        }
    }

    pub fn report(&self) {
        println!("render check RAM: {} frames, {} identical", self.ram_frames, self.ram_same);
        println!("render check VRAM: {} frames, {} identical, {:.1} differing pixels a frame", self.img_frames, self.img_same, self.img_diff as f64 / self.img_frames.max(1) as f64);
        println!(
            "render check: {} frames, {} identical; {} blits expected, {} missing, {} extra; no rewrite: {:08X?}",
            self.frames, self.same, self.blits, self.missing, self.extra, self.errors
        );
    }
}
