//! umk3: run and verify the Rust TMS34010 interpreter on the UMK3 program ROM.
//!
//!   umk3 run PROG.bin [STEPS] [--cmos CMOS.bin] [--gfx GFX.bin]
//!       Reset and execute up to STEPS instructions (default 1,000,000).
//!
//!   umk3 compare PROG.bin TRACE [--max N] [--cmos CMOS.bin] [--gfx GFX.bin]
//!       Lockstep check against a MAME trace that logs the full register
//!       state before every instruction (tools/cpu_compare.sh makes one):
//!           R <pc> <st> <a0..a14> <sp> <b0..b14>|<MAME disassembly>
//!       Interrupts are injected where MAME took them. When an instruction
//!       touched hardware that is not emulated yet, registers are taken from
//!       MAME ("hw sync"). Any other difference stops the run with a report.

mod blitter;
mod wolfunit;

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::process::ExitCode;
use tms34010::{Bus, Cpu, Fault};
use wolfunit::Wolf;

const RETI: u16 = 0x0940;

const VECTORS: [(u32, &str); 6] = [
    (0xffff_fee0, "NMI"),
    (0xffff_fec0, "HI"),
    (0xffff_fea0, "DI"),
    (0xffff_fe80, "WV"),
    (0xffff_ffc0, "INT1"),
    (0xffff_ffa0, "INT2"),
];

struct Opts<'a> {
    cmos: Option<&'a str>,
    gfx: Option<&'a str>,
}

fn load(prog: &str, o: &Opts) -> (Cpu, Wolf) {
    let image = std::fs::read(prog).unwrap_or_else(|e| panic!("{prog}: {e}"));
    let mut bus = Wolf::new(&image);
    if let Some(path) = o.gfx {
        bus.gfx = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
    if let Some(path) = o.cmos {
        // MAME's nvram file: the CMOS words, little-endian.
        let data = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(data.len(), bus.cmos.len() * 2, "{path}: wrong CMOS size");
        for (w, c) in bus.cmos.iter_mut().zip(data.chunks(2)) {
            *w = u16::from_le_bytes([c[0], c[1]]);
        }
    }
    let mut cpu = Cpu::new();
    cpu.reset(&mut bus);
    (cpu, bus)
}

fn run(prog: &str, steps: u64, o: &Opts) -> ExitCode {
    let (mut cpu, mut bus) = load(prog, o);
    for n in 0..steps {
        bus.now = cpu.cycles;
        let was = bus.irq;
        bus.update();
        cpu.set_int1(bus.irq);
        if bus.irq && !was {
            cpu.check_interrupt(&mut bus);
        }
        if let Err(f) = cpu.step(&mut bus) {
            println!("stopped after {n} instructions: {f:?}");
            return ExitCode::FAILURE;
        }
    }
    println!("ran {steps} instructions, PC={:08X} cycles={} blits={}", cpu.pc, cpu.cycles, bus.blits);
    ExitCode::SUCCESS
}

/// One MAME trace record: state before executing the instruction at `pc`.
struct Rec {
    pc: u32,
    st: u32,
    regs: [u32; 31],
    text: String,
}

fn parse(line: &str) -> Option<Rec> {
    let rest = line.strip_prefix("R ")?;
    let (vals, text) = rest.split_once('|')?;
    let v: Vec<u32> = vals.split_whitespace().map(|x| u32::from_str_radix(x, 16).unwrap_or(0)).collect();
    if v.len() != 33 {
        return None;
    }
    let mut regs = [0u32; 31];
    // a0..a14 sp -> regs[0..16]; b0..b14 -> regs[30 - n]
    regs[..16].copy_from_slice(&v[2..18]);
    for n in 0..15 {
        regs[30 - n] = v[18 + n];
    }
    Some(Rec { pc: v[0], st: v[1], regs, text: text.trim_end().to_string() })
}

fn reg_name(i: usize) -> String {
    match i {
        0..=14 => format!("A{i}"),
        15 => "SP".into(),
        _ => format!("B{}", 30 - i),
    }
}

fn diff(cpu: &Cpu, r: &Rec) -> Vec<String> {
    let mut out = vec![];
    if cpu.pc != r.pc {
        out.push(format!("PC ours {:08X} MAME {:08X}", cpu.pc, r.pc));
    }
    if cpu.st != r.st {
        out.push(format!("ST ours {:08X} MAME {:08X}", cpu.st, r.st));
    }
    for i in 0..31 {
        if cpu.regs[i] as u32 != r.regs[i] {
            out.push(format!("{} ours {:08X} MAME {:08X}", reg_name(i), cpu.regs[i] as u32, r.regs[i]));
        }
    }
    out
}

fn compare(prog: &str, trace: &str, max: u64, o: &Opts) -> ExitCode {
    let (mut cpu, mut bus) = load(prog, o);
    cpu.auto_interrupts = false;
    cpu.gfx_split = true;
    let reader = BufReader::with_capacity(1 << 20, File::open(trace).unwrap_or_else(|e| panic!("{trace}: {e}")));
    let mut history: VecDeque<String> = VecDeque::with_capacity(40);
    let (mut n, mut syncs, mut irqs) = (0u64, 0u64, 0u64);
    let mut sync_sites: std::collections::BTreeMap<u32, u64> = Default::default();
    let mut irq_counts: std::collections::BTreeMap<&str, u64> = Default::default();
    let mut touched = false;
    let mut last_hw = 0u32;
    // Stack pointers of interrupt frames pushed right after an instruction
    // that read unemulated hardware: the ST saved in them is ours, not MAME's.
    let mut tainted_frames: Vec<u32> = vec![];

    for line in reader.lines() {
        let Ok(line) = line else { break };
        let Some(rec) = parse(&line) else { continue };

        // A FILL/PIXBLT is drawn but its cycles not yet eaten. MAME re-runs it
        // (P set) until they are: skip those records; once MAME moves on, finish it.
        if cpu.gfx_pending(&mut bus) {
            if rec.pc == cpu.pc && rec.st == cpu.st {
                let d = diff(&cpu, &rec);
                if d.is_empty() {
                    continue;
                }
            } else if let Err(f) = cpu.step(&mut bus) {
                println!("STOP completing graphics op: {f:?}");
                return ExitCode::FAILURE;
            }
        }

        // MAME took an interrupt before this instruction?
        if cpu.pc != rec.pc {
            for (v, name) in VECTORS {
                let target = cpu.rlong(&mut bus, v) & !0xf;
                if target == rec.pc {
                    if touched {
                        // Interrupt entry leaves the general registers alone:
                        // take MAME's values for them now (not SP).
                        for i in (0..31).filter(|&i| i != 15) {
                            cpu.regs[i] = rec.regs[i] as i32;
                        }
                    }
                    cpu.take_interrupt(&mut bus, v);
                    if touched {
                        tainted_frames.push(cpu.regs[15] as u32);
                    }
                    irqs += 1;
                    *irq_counts.entry(name).or_default() += 1;
                    break;
                }
            }
        }

        let d = diff(&cpu, &rec);
        if !d.is_empty() {
            if touched && cpu.pc == rec.pc {
                // Previous instruction read hardware we don't emulate: take MAME's values.
                for i in 0..31 {
                    cpu.regs[i] = rec.regs[i] as i32;
                }
                cpu.st = rec.st;
                syncs += 1;
                *sync_sites.entry(cpu.ppc).or_default() += 1;
            } else {
                println!("DIVERGENCE after {n} instructions ({syncs} hw syncs, {irqs} interrupts)");
                println!("last instructions (MAME):");
                for h in &history {
                    println!("  {h}");
                }
                println!("next (MAME): {:08X}: {}", rec.pc, rec.text);
                for x in d {
                    println!("  {x}");
                }
                if touched {
                    println!("  (previous instruction touched hardware at {last_hw:08X})");
                }
                return ExitCode::FAILURE;
            }
        }

        if history.len() == 32 {
            history.pop_front();
        }
        history.push_back(format!("{:08X}: {}", rec.pc, rec.text));

        // RETI from a tainted frame restores our (stale) ST: accept MAME's after it.
        let mut reti_tainted = false;
        if !tainted_frames.is_empty() && bus.read_word(cpu.pc) == RETI {
            let sp = cpu.regs[15] as u32;
            if let Some(i) = tainted_frames.iter().position(|&f| f == sp) {
                tainted_frames.remove(i);
                reti_tainted = true;
            }
        }

        bus.now = cpu.cycles;
        bus.update();
        cpu.set_int1(bus.irq);
        bus.touched_hw = false;
        if let Err(Fault::Unimplemented { pc, op, what }) = cpu.step(&mut bus) {
            println!("STOP after {n} instructions: {what} {op:04X} at {pc:08X} ({})", rec.text);
            report(n, syncs, irqs, &irq_counts, &sync_sites);
            return ExitCode::FAILURE;
        }
        touched = bus.touched_hw || cpu.touched_io || reti_tainted;
        last_hw = if bus.touched_hw { bus.last_hw } else { 0xC000_0000 };
        n += 1;
        if n % 10_000_000 == 0 {
            eprintln!("{n} instructions match ({syncs} hw syncs, {irqs} interrupts)");
        }
        if n >= max {
            break;
        }
    }
    report(n, syncs, irqs, &irq_counts, &sync_sites);
    println!("blits: {}", bus.blits);
    ExitCode::SUCCESS
}

fn report(
    n: u64,
    syncs: u64,
    irqs: u64,
    irq_counts: &std::collections::BTreeMap<&str, u64>,
    sync_sites: &std::collections::BTreeMap<u32, u64>,
) {
    println!("{n} instructions matched MAME");
    println!("interrupts injected: {irqs} {irq_counts:?}");
    println!("hw syncs: {syncs} at {} instruction sites", sync_sites.len());
    let mut top: Vec<_> = sync_sites.iter().collect();
    top.sort_by(|a, b| b.1.cmp(a.1));
    for (pc, c) in top.iter().take(10) {
        println!("  {pc:08X}  {c}");
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let max = args
        .iter()
        .position(|a| a == "--max")
        .and_then(|i| args.get(i + 1))
        .map(|v| v.parse().expect("--max N"))
        .unwrap_or(u64::MAX);
    let opt = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str);
    let o = Opts { cmos: opt("--cmos"), gfx: opt("--gfx") };
    match args.get(1).map(String::as_str) {
        Some("run") if args.len() >= 3 => run(&args[2], args.get(3).filter(|s| !s.starts_with("--")).map_or(1_000_000, |s| s.parse().unwrap()), &o),
        Some("compare") if args.len() >= 4 => compare(&args[2], &args[3], max, &o),
        _ => {
            eprintln!("usage: umk3 run PROG.bin [STEPS] [--cmos F] [--gfx F] | umk3 compare PROG.bin TRACE [--max N] [--cmos F] [--gfx F]");
            ExitCode::FAILURE
        }
    }
}

