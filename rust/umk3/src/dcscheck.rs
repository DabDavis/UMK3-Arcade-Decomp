//! `umk3 dcscheck SND.bin LATCHLOG [--halves N]`: the native DCS sound board
//! (umk3-port's `native::dcs`, the sound program translated to Rust)
//! against this repo's ADSP-2105 interpreter running the same program on
//! the same memory model.
//!
//! Both are driven the native way (see dcs.rs in umk3-rust): command bytes
//! raise IRQ2 between yields, and each half buffer the DAC plays the half
//! I7 is in and the program runs on to its next DAC wait. The bytes and
//! their times come from a latch log (`UMK3_LATCHLOG`, "MAIN W" lines);
//! a byte is delivered before the half buffer its time falls in.
//!
//! After every delivery and every half buffer the whole state is compared:
//! registers, stacks, data/program/internal RAM and the samples.

use adsp2100::{Adsp, Bus, Event, IRQ2};
use std::process::ExitCode;
use umk3_port::native::dcs::{Dcs, SAMPLE_RATE};
use umk3_port::native::dcs_prog::YIELDS;

/// The interpreter's view of a `Dcs` used as memory only.
struct RefBus<'a> {
    d: &'a mut Dcs,
    /// The input latch was read (IRQ2 goes low: auto-ack).
    acked: bool,
}

impl Bus for RefBus<'_> {
    fn data_read(&mut self, a: u32) -> u16 {
        if (0x3400..=0x3403).contains(&(a & 0x3fff)) {
            self.acked = true;
        }
        self.d.read_dm(a as u16)
    }
    fn data_write(&mut self, a: u32, d: u16) {
        self.d.write_dm(a as u16, d)
    }
    fn program_read(&mut self, a: u32) -> u32 {
        self.d.read_pm(a as u16)
    }
    fn program_write(&mut self, a: u32, d: u32) {
        self.d.write_pm(a as u16, d)
    }
}

/// The reference: interpreter + memory, and the DAC as MAME's HLE has it.
struct Ref {
    cpu: Adsp,
    d: Dcs,
    dac: Option<(usize, u16, u16)>,
    samples: Vec<i16>,
    steps: u64,
}

impl Ref {
    fn step(&mut self) {
        let mut bus = RefBus { d: &mut self.d, acked: false };
        self.cpu.step(&mut bus);
        self.steps += 1;
        if bus.acked {
            self.cpu.set_input(IRQ2, false);
        }
        for (_, e) in std::mem::take(&mut self.cpu.events) {
            if let Event::SportTx(1, _) = e {
                let c = self.d.control;
                if c[31] & 0x0800 != 0 && c[15] & 0x0002 != 0 {
                    let ireg = (c[15] as usize >> 9) & 7;
                    let mreg = ((c[15] as usize >> 7) & 3) | (ireg & 4);
                    let source = self.cpu.i[ireg] & !0xf;
                    self.dac = Some((ireg, self.cpu.l[ireg] as u16, self.cpu.m[mreg] as u16));
                    self.cpu.set_i(ireg, source);
                } else {
                    self.dac = None;
                }
            }
        }
    }

    /// Run to the next yield (at least one instruction).
    fn run(&mut self) -> Result<(), String> {
        let start = self.steps;
        loop {
            self.step();
            if YIELDS.contains(&self.cpu.pc) {
                return Ok(());
            }
            if self.d.reboot {
                return Err("reboot".into());
            }
            if self.steps - start > 50_000_000 {
                return Err(format!("no yield in 50M steps, pc {:04X}", self.cpu.pc));
            }
        }
    }

    fn irq(&mut self, b: u8) -> Result<(), String> {
        self.d.input = b as u16;
        self.cpu.set_input(IRQ2, true);
        self.take()
    }

    /// An IRQ due is taken and its handler run back to the yield.
    fn take(&mut self) -> Result<(), String> {
        let (pc, sp) = (self.cpu.pc, self.cpu.stat_sp);
        self.cpu.check_irqs();
        if self.cpu.pc != pc {
            while self.cpu.pc != pc || self.cpu.stat_sp != sp {
                self.step();
                if self.steps > 2_000_000_000 {
                    return Err("IRQ handler never returned".into());
                }
            }
        }
        Ok(())
    }

    fn half(&mut self) -> Result<(), String> {
        if let Some((ireg, size, incs)) = self.dac {
            let mut reg = self.cpu.i[ireg] as i32;
            let incs = incs.max(1) as i32;
            for _ in 0..size as i32 / (2 * incs) {
                let s = self.d.read_dm(reg as u16 & 0x3fff) as i16;
                self.samples.push(s);
                reg += incs;
            }
            let base = self.cpu.base[ireg] as i32;
            if reg >= base + size as i32 {
                reg = base;
            }
            self.cpu.set_i(ireg, reg as u32);
        }
        self.take()?;
        self.run()
    }
}

fn compare(n: &Dcs, r: &Ref) -> Vec<String> {
    let mut bad = vec![];
    let c = &r.cpu;
    let mut chk = |what: &str, a: String, b: String| {
        if a != b {
            bad.push(format!("{what}: native {a} interpreter {b}"));
        }
    };
    let core = |k: &umk3_port::native::dcs::Core| {
        format!("ax0={:04X} ax1={:04X} ay0={:04X} ay1={:04X} ar={:04X} af={:04X} mx0={:04X} mx1={:04X} my0={:04X} my1={:04X} mr={:012X} mf={:04X} si={:04X} se={:04X} sb={:04X} sr={:08X}",
            k.ax0, k.ax1, k.ay0, k.ay1, k.ar, k.af, k.mx0, k.mx1, k.my0, k.my1, k.mr & 0xffff_ffff_ffff, k.mf, k.si, k.se, k.sb, k.sr)
    };
    let rcore = |k: &adsp2100::Core| {
        format!("ax0={:04X} ax1={:04X} ay0={:04X} ay1={:04X} ar={:04X} af={:04X} mx0={:04X} mx1={:04X} my0={:04X} my1={:04X} mr={:012X} mf={:04X} si={:04X} se={:04X} sb={:04X} sr={:08X}",
            k.ax0, k.ax1, k.ay0, k.ay1, k.ar, k.af, k.mx0, k.mx1, k.my0, k.my1, k.mr & 0xffff_ffff_ffff, k.mf, k.si, k.se, k.sb, k.sr)
    };
    chk("pc", format!("{:04X}", n.pc), format!("{:04X}", c.pc));
    chk("core", core(&n.c), rcore(&c.core));
    chk("alt", core(&n.alt), rcore(&c.alt));
    chk("i", format!("{:X?}", n.i), format!("{:X?}", c.i.map(|v| v as u16)));
    chk("m", format!("{:?}", n.m), format!("{:?}", c.m.map(|v| v as i16)));
    chk("l", format!("{:X?}", n.l), format!("{:X?}", c.l.map(|v| v as u16)));
    chk("base", format!("{:X?}", n.base), format!("{:X?}", c.base.map(|v| v as u16)));
    chk("astat", format!("{:02X}", n.astat), format!("{:02X}", c.astat));
    chk("mstat", format!("{:02X}", n.mstat), format!("{:02X}", c.mstat));
    chk("sstat", format!("{:02X}", n.sstat), format!("{:02X}", c.sstat));
    chk("cntr", format!("{:X}", n.cntr), format!("{:X}", c.cntr & 0xffff));
    chk("px", format!("{:02X}", n.px), format!("{:02X}", c.px));
    chk("imask", format!("{:02X}", n.imask), format!("{:02X}", c.imask));
    chk("loop", format!("{:X}", n.loop_addr), format!("{:X}", c.loop_addr));
    chk("stacks", format!("{} {} {} {}", n.pc_sp, n.cntr_sp, n.stat_sp, n.loop_sp), format!("{} {} {} {}", c.pc_sp, c.cntr_sp, c.stat_sp, c.loop_sp));
    chk("pc stack", format!("{:X?}", &n.pc_stack[..n.pc_sp]), format!("{:X?}", &c.pc_stack[..c.pc_sp]));
    chk("cntr stack", format!("{:X?}", &n.cntr_stack[..n.cntr_sp]), format!("{:X?}", c.cntr_stack[..c.cntr_sp].iter().map(|&v| v as u16).collect::<Vec<_>>()));
    chk("loop stack", format!("{:X?}", &n.loop_stack[..n.loop_sp]), format!("{:X?}", &c.loop_stack[..c.loop_sp]));
    let diff = |a: &[u16], b: &[u16], base: usize| a.iter().zip(b).position(|(x, y)| x != y).map(|i| format!("first at {:04X}: {:04X} vs {:04X}", base + i, a[i], b[i]));
    if let Some(d) = diff(&n.dm, &r.d.dm, 0) {
        bad.push(format!("dm {d}"));
    }
    if let Some(d) = diff(&n.iram, &r.d.iram, 0x3800) {
        bad.push(format!("iram {d}"));
    }
    if let Some(i) = n.pm.iter().zip(&r.d.pm).position(|(x, y)| x != y) {
        bad.push(format!("pm first at {i:04X}: {:06X} vs {:06X}", n.pm[i], r.d.pm[i]));
    }
    bad
}

pub fn dcscheck(snd: &str, log: &str, args: &[String]) -> ExitCode {
    let rom = std::fs::read(snd).expect("sound ROM");
    let text = std::fs::read_to_string(log).expect("latch log");
    // "MAIN W 00E7 0002.110,921,280": byte and seconds.
    // --phase N: the half-buffer grid starts N samples late (to line it up
    // with an emulated run's DAC timer).
    let phase: f64 = args.iter().position(|a| a == "--phase").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let mut bytes: Vec<(u64, u8)> = vec![];
    for l in text.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() == 4 && f[0] == "MAIN" && f[1] == "W" {
            let b = u16::from_str_radix(f[2], 16).unwrap() as u8;
            let t: f64 = f[3].replace(',', "").parse().unwrap();
            bytes.push((((t * SAMPLE_RATE as f64 - phase).max(0.0) / 240.0) as u64, b));
        }
    }
    let halves: u64 = args.iter().position(|a| a == "--halves").and_then(|i| args.get(i + 1)).and_then(|s| s.parse().ok())
        .unwrap_or_else(|| bytes.last().map_or(0, |b| b.0 + 100));
    eprintln!("{} bytes over {} half buffers", bytes.len(), halves);

    let mut n = Dcs::new(rom.clone());
    let mut r = Ref { cpu: Adsp::new(), d: Dcs::new(rom), dac: None, samples: vec![], steps: 0 };
    let (mut started, mut booting) = (false, false);
    let mut k = 0;
    let mut fails = 0;
    let (mut nonzero, mut all) = (0usize, Vec::<i16>::new());
    let t0 = std::time::Instant::now();
    for h in 0..halves {
        while k < bytes.len() && bytes[k].0 <= h {
            let b = bytes[k].1;
            k += 1;
            n.write_latch(b);
            if !started {
                // Power-on: the bytes are swallowed until page 1 boots.
                booting = true;
                r.d.input = b as u16;
                continue;
            } else if let Err(e) = r.irq(b) {
                eprintln!("half {h}: interpreter: {e}");
                return ExitCode::FAILURE;
            }
            let bad = compare(&n, &r);
            if !bad.is_empty() {
                eprintln!("half {h}, after byte {b:02X} (#{k}):");
                for b in &bad {
                    eprintln!("  {b}");
                }
                fails += 1;
                if fails > 3 {
                    return ExitCode::FAILURE;
                }
            }
        }
        if booting && !started {
            // Page 1 boots as time moves on.
            started = true;
            n.boot_if_pending();
            r.d.load_page1();
            r.cpu.reset();
            r.cpu.pc = 0;
            if let Err(e) = r.run() {
                eprintln!("half {h}: interpreter: {e}");
                return ExitCode::FAILURE;
            }
            let bad = compare(&n, &r);
            if !bad.is_empty() {
                eprintln!("half {h}, boot:");
                for b in &bad {
                    eprintln!("  {b}");
                }
                return ExitCode::FAILURE;
            }
        }
        if !started {
            continue;
        }
        n.half();
        if let Err(e) = r.half() {
            eprintln!("half {h}: interpreter: {e}");
            return ExitCode::FAILURE;
        }
        let mut bad = compare(&n, &r);
        let ns = std::mem::take(n.pending_samples());
        nonzero += ns.iter().filter(|&&v| v != 0).count();
        all.extend_from_slice(&ns);
        let rs = std::mem::take(&mut r.samples);
        if ns != rs {
            bad.push(format!("samples differ ({} vs {})", ns.len(), rs.len()));
        }
        if !bad.is_empty() {
            eprintln!("half {h}:");
            for b in &bad {
                eprintln!("  {b}");
            }
            fails += 1;
            if fails > 3 {
                return ExitCode::FAILURE;
            }
        }
    }
    eprintln!("{} interpreted instructions, {:.1} s, {} mismatches; {} samples, {} nonzero", r.steps, t0.elapsed().as_secs_f64(), fails, all.len(), nonzero);
    if let Some(p) = args.iter().position(|a| a == "--wav").and_then(|i| args.get(i + 1)) {
        let mut w = vec![];
        let len = all.len() as u32 * 2;
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + len).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
        w.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&len.to_le_bytes());
        for v in &all {
            w.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(p, w).expect("--wav");
    }
    if fails == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
