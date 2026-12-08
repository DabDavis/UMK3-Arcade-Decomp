//! umk3: run and verify the Rust TMS34010 interpreter on the UMK3 program ROM.
//!
//!   umk3 run PROG.bin [STEPS] [--cmos CMOS.bin] [--nvram F] [--gfx GFX.bin] [--snap DIR [--every N]]
//!       Reset and execute up to STEPS instructions (default 1,000,000).
//!       With --snap, write every Nth frame (default 60) to DIR/fNNNNNN.ppm.
//!
//!   umk3 abcheck PROG.bin [STEPS] [run options]
//!       Run the recompiled code (--recomp: main CPU, and the sound CPU's
//!       with --snd) and the interpreters side by side and compare the whole
//!       CPU, sound CPU and scheduler state after every recompiled run, and
//!       memory once a frame.
//!
//!   umk3 dcscheck SND.bin LATCHLOG [--phase N] [--wav OUT]   (feature port)
//!       The native DCS sound board (umk3-rust's translated sound program)
//!       against the ADSP-2105 interpreter, fed the command bytes of a latch
//!       log (UMK3_LATCHLOG), compared after every byte and half buffer.
//!
//!   umk3 compare PROG.bin TRACE [--max N] [--cmos CMOS.bin] [--gfx GFX.bin] [--snap DIR [--every N]]
//!       Lockstep check against a MAME trace that logs the full register
//!       state before every instruction (tools/cpu_compare.sh makes one):
//!           R <pc> <st> <a0..a14> <sp> <b0..b14> [<totalcycles>]|<MAME disassembly>
//!       Cycle counts are checked too (if the trace has them), and we take
//!       interrupts from our own timers; any MAME took that we did not are
//!       reported and injected. When an instruction
//!       touched hardware that is not emulated yet, registers are taken from
//!       MAME ("hw sync"). Any other difference stops the run with a report.

#[cfg(feature = "window")]
mod audio;
mod blitter;
mod bot;
mod dcs;
#[cfg(feature = "port")]
mod dcscheck;
mod hle;
mod input;
#[cfg(feature = "port")]
mod native;
#[cfg(feature = "window")]
mod play;
mod recomp;
mod security;
mod wolfunit;

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::process::ExitCode;
use tms34010::{Bus, Cpu, Fault};
use wolfunit::{Time, Wolf};

const RETI: u16 = 0x0940;

const VECTORS: [(u32, &str); 6] = [
    (0xffff_fee0, "NMI"),
    (0xffff_fec0, "HI"),
    (0xffff_fea0, "DI"),
    (0xffff_fe80, "WV"),
    (0xffff_ffc0, "INT1"),
    (0xffff_ffa0, "INT2"),
];

#[derive(Clone, Copy)]
struct Opts<'a> {
    cmos: Option<&'a str>,
    gfx: Option<&'a str>,
    snap: Option<&'a str>,
    every: u64,
    /// --dump N: at frame N write palette, I/O registers and VRAM (as the CPU
    /// sees it) to SNAP/ours/dump.txt, one hex word per line.
    dump: Option<u64>,
    /// --inputs FILE: input script (input.rs) driving the ports.
    inputs: Option<&'a str>,
    /// --snd FILE: sound ROM image (tools/prep_snd.py); runs the DCS board.
    snd: Option<&'a str>,
    /// --wav FILE: write the sound output (needs --snd).
    wav: Option<&'a str>,
    /// --pic FILE: the security PIC's program (U64 dump, tools/prep_pic.py);
    /// runs the PIC instead of simulating its replies.
    pic: Option<&'a str>,
    /// --watch A[+N][,B..]: RAM or CMOS words (bit addresses, hex; +N: N words) whose changes `run`
    /// logs with the writing instruction (forces the interpreter).
    watch: Option<&'a str>,
    /// --procs F[,F..]: `run` lists the active processes at these frames.
    procs: Option<&'a str>,
    /// --at A[,B..]: `run` logs each time execution reaches these addresses
    /// (forces the interpreter).
    at: Option<&'a str>,
    /// --poke A=V@F[,..]: `run` writes RAM or CMOS word A (bit address, hex) = V (hex)
    /// once frame F (decimal) is reached (forces the interpreter). A may be
    /// [P]+OFF: OFF bits past the long stored at P, read at that frame.
    poke: Option<&'a str>,
    /// --pcs FILE: `run` writes every executed program-ROM address, one hex
    /// per line (flow.py --entries input; forces the interpreter).
    pcs: Option<&'a str>,
    /// --jumps FILE: `run` writes the targets of the register jumps it saw
    /// (JUMP/CALL Rn, EXGPC): SITE TARGET COUNT per line (forces the interpreter).
    jumps: Option<&'a str>,
    /// --dsw HEX: the DIP switch word (port 187FFA0, active low) instead of
    /// wolfunit::DSW_DEFAULT (MAME's defaults, FD7Dh).
    dsw: Option<u16>,
    /// --nvram FILE: CMOS kept between sessions: loaded from FILE if it
    /// exists (else from --cmos), written back while running and at exit.
    nvram: Option<&'a str>,
    /// --recomp: run the recompiled code where there is some.
    recomp: bool,
    /// --bot: `run` plays P1 (bot.rs) and always wins; overrides --inputs.
    bot: bool,
    /// --tower N: the bot's tower on "choose your destiny" (0 Novice .. 3).
    tower: u64,
    /// --native: run the rewritten functions (umk3-rust) instead of the ROM code.
    #[cfg_attr(not(feature = "port"), allow(dead_code))]
    native: bool,
}

/// The visible picture as MAME's screen has it: x 101-500, y 20-273.
const VIS_X: (usize, usize) = (101, 501);
const VIS_Y: (usize, usize) = (20, 274);
const VIS_W: usize = VIS_X.1 - VIS_X.0;
const VIS_H: usize = VIS_Y.1 - VIS_Y.0;

/// Palette indices of the frame being scanned out.
struct Frame {
    px: Vec<u16>,
    count: u64,
    last_v: u16,
    /// Copy scanlines into `px`. Only snapshots and the window look at the
    /// pixels; the display timing and interrupts run either way.
    draw: bool,
}

impl Frame {
    fn new(draw: bool) -> Self {
        // MAME counts a frame at time 0 (its screen starts in vertical blank),
        // so our first complete frame is its frame 1.
        Frame { px: vec![0; VIS_W * VIS_H], count: 1, last_v: 0, draw }
    }

    /// MAME midtunit_video_device::scanline_update.
    fn line(&mut self, vram: &[u16], vcount: u16, p: &tms34010::DisplayParams) {
        let y = vcount as usize;
        if !self.draw || !(VIS_Y.0..VIS_Y.1).contains(&y) {
            return;
        }
        let src = ((p.rowaddr as usize) << 9) & 0x3fe00;
        let mut col = (p.coladdr as usize) << 1;
        let row = &mut self.px[(y - VIS_Y.0) * VIS_W..][..VIS_W];
        row.fill(0);
        for x in p.heblnk as usize..p.hsblnk as usize {
            if (VIS_X.0..VIS_X.1).contains(&x) {
                row[x - VIS_X.0] = vram[src + (col & 0x1ff)] & 0x7fff;
            }
            col += 1;
        }
    }

    /// Binary PPM through the xRGB-555 palette.
    fn save(&self, path: &str, palette: &[u16]) {
        let mut out = format!("P6\n{VIS_W} {VIS_H}\n255\n").into_bytes();
        let c5 = |v: u16| ((v & 31) << 3 | (v & 31) >> 2) as u8;
        for &i in &self.px {
            let c = palette[i as usize];
            out.extend([c5(c >> 10), c5(c >> 5), c5(c)]);
        }
        std::fs::write(path, out).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
}

fn load(prog: &str, o: &Opts) -> (Cpu, Wolf) {
    let image = std::fs::read(prog).unwrap_or_else(|e| panic!("{prog}: {e}"));
    let mut bus = Wolf::new(&image);
    if let Some(d) = o.dsw {
        bus.ports[2] = d;
    }
    if let Some(path) = o.gfx {
        bus.gfx = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    }
    if let Some(path) = o.pic {
        let rom = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        bus.security = wolfunit::Security::Pic(Box::new(security::Pic::new(&rom)));
    }
    if let Some(path) = o.snd {
        let rom = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut d = Box::new(dcs::Dcs::new(rom));
        // --recomp: the sound CPU's recompiled code too, if this build has it.
        if o.recomp && !d.enable_recomp() {
            eprintln!("--recomp: no recompiled sound-CPU code in this build (make adsprecomp); interpreting it");
        }
        bus.sound = wolfunit::Sound::Dcs(d);
    }
    let cmos = o.nvram.filter(|p| std::path::Path::new(p).exists()).or(o.cmos);
    if let Some(path) = cmos {
        // MAME's nvram file: the CMOS words, little-endian.
        let data = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert_eq!(data.len(), bus.cmos.len() * 2, "{path}: wrong CMOS size");
        for (w, c) in bus.cmos.iter_mut().zip(data.chunks(2)) {
            *w = u16::from_le_bytes([c[0], c[1]]);
        }
    }
    let mut cpu = Cpu::new();
    cpu.set_screen(wolfunit::screen());
    cpu.reset(&mut bus);
    (cpu, bus)
}

/// When a frame is complete (VCOUNT reached vertical blank), return its
/// number; with --snap, save every Nth one.
fn frame_end(f: &mut Frame, cpu: &Cpu, bus: &Wolf, o: &Opts) -> Option<u64> {
    let v = cpu.io[tms34010::ioreg::VCOUNT];
    let last = std::mem::replace(&mut f.last_v, v);
    if v == last || v as usize != VIS_Y.1 {
        return None;
    }
    let done = f.count;
    f.count += 1;
    let Some(dir) = o.snap else { return Some(done) };
    if done % o.every == 0 {
        f.save(&format!("{dir}/f{done:06}.ppm"), &bus.palette);
    }
    if o.dump == Some(done) {
        let mut t = String::new();
        for w in &bus.palette {
            t += &format!("P {w:04X}\n");
        }
        for w in &cpu.io {
            t += &format!("I {w:04X}\n");
        }
        t += &format!("C {:04X}\n", bus.control);
        for a in (0..0x40_0000u32).step_by(16) {
            t += &format!("V {:04X}\n", bus.peek_vram(a));
        }
        std::fs::write(format!("{dir}/dump.txt"), t).unwrap();
    }
    Some(done)
}

/// Writes the CMOS to a file (MAME's nvram format) when it has changed.
struct Nvram {
    path: String,
    saved: Vec<u16>,
}

impl Nvram {
    fn new(path: &str, bus: &Wolf) -> Self {
        let exists = std::path::Path::new(path).exists();
        // A new file is written at the first save, even if nothing changed.
        let saved = if exists { bus.cmos.clone() } else { vec![] };
        Nvram { path: path.to_string(), saved }
    }

    /// Save if the CMOS differs from the last save. Written to a temporary
    /// file and renamed, so a crash never leaves a half-written one.
    fn save(&mut self, bus: &Wolf) {
        if bus.cmos == self.saved {
            return;
        }
        let bytes: Vec<u8> = bus.cmos.iter().flat_map(|w| w.to_le_bytes()).collect();
        let tmp = format!("{}.tmp", self.path);
        match std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &self.path)) {
            Ok(()) => self.saved = bus.cmos.clone(),
            Err(e) => eprintln!("{}: {e}", self.path),
        }
    }
}

/// Sound output to a 16-bit mono WAV file.
struct Wav {
    path: String,
    data: Vec<i16>,
    rate: f64,
}

impl Wav {
    fn create(path: &str) -> Self {
        Wav { path: path.to_string(), data: vec![], rate: 31250.0 }
    }

    /// Take the sound board's samples so far (with the silence before
    /// the DAC started, so the file's time 0 is power-on, as MAME's is).
    fn add(&mut self, bus: &mut Wolf) {
        if let wolfunit::Sound::Dcs(d) = &mut bus.sound {
            self.rate = d.sample_rate();
            if self.data.is_empty() {
                if let Some(t) = d.dac_started() {
                    let n = (t as f64 * 1e-18 * self.rate).round() as usize;
                    self.data.resize(n, 0);
                }
            }
            self.data.append(&mut d.take_samples());
        }
    }

    fn finish(&self) {
        let rate = self.rate.round() as u32;
        let n = self.data.len() as u32 * 2;
        let mut out = Vec::with_capacity(44 + n as usize);
        out.extend(b"RIFF");
        out.extend((36 + n).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes()); // PCM
        out.extend(1u16.to_le_bytes()); // mono
        out.extend(rate.to_le_bytes());
        out.extend((rate * 2).to_le_bytes());
        out.extend(2u16.to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend(n.to_le_bytes());
        for s in &self.data {
            out.extend(s.to_le_bytes());
        }
        std::fs::write(&self.path, out).unwrap_or_else(|e| panic!("{}: {e}", self.path));
        println!("wrote {} ({:.1} s at {rate} Hz)", self.path, self.data.len() as f64 / rate as f64);
    }
}

/// Apply the input script's values for the frame just completed.
fn apply_inputs(script: &mut Option<input::Script>, bus: &mut Wolf, done: Option<u64>) {
    if let (Some(s), Some(k)) = (script.as_mut(), done) {
        if let Some([a, b, c]) = s.at(k) {
            bus.ports[0] = a;
            bus.ports[1] = b;
            bus.ports[3] = c;
        }
    }
}

/// Bring timers up to the cycle count before an instruction: DMA done,
/// scanlines. MAME takes an interrupt as soon as one is pending, enabled
/// and IE is set, so checking before each instruction matches it.
///
/// Also ends the MAME timeslices that are over: a slice runs to the next
/// timer, and the main CPU executes the instructions that start before that
/// time's cycle; an instruction that synchronizes ends it early, at the
/// instruction's end. The devices that run after the main CPU (the PIC)
/// catch up at each slice end.
fn tick(cpu: &mut Cpu, bus: &mut Wolf, f: &mut Frame) {
    bus.now = cpu.cycles;
    let sync = bus.sync_at.take();
    if sync.is_some() || cpu.cycles >= bus.slice_cycle {
        // The main CPU's part of the timeslice is done, or it called
        // synchronize(): that timer is now the first, so the slice ends
        // after this instruction (MAME abort_timeslice).
        if let Some(at) = sync {
            bus.note_sync(at);
        }
        // Like every CPU that ran, the main CPU lowers the slice's end to
        // its own time if it stopped short of it (whole cycles, or aborted).
        let local = cpu.cycles as Time * wolfunit::AS_PER_CYCLE;
        if local < bus.slice_target {
            bus.slice_target = local.max(bus.base);
        }
        let line = |cpu: &Cpu| cpu.next_scanline_px().map_or(Time::MAX, |p| p as Time * wolfunit::AS_PER_PIXEL);
        loop {
            if bus.finish_slice(bus.slice_target, line(cpu)) {
                cpu.video_update_one(&mut |v, p| f.line(&bus.vram, v, p));
            }
            let t = bus.next_target(line(cpu));
            bus.slice_target = t;
            if wolfunit::cycle_of(t) > cpu.cycles {
                bus.slice_cycle = wolfunit::cycle_of(t);
                break;
            }
        }
    }
    bus.update();
    cpu.set_int1(bus.irq);
    cpu.video_update(|v, p| f.line(&bus.vram, v, p));
}

/// A whole machine as `run` drives it.
struct Machine {
    cpu: Cpu,
    bus: Wolf,
    frame: Frame,
    script: Option<input::Script>,
    wav: Option<Wav>,
    bot: Option<bot::Bot>,
    #[cfg(feature = "port")]
    natives: Option<native::Natives>,
}

impl Machine {
    fn new(prog: &str, o: &Opts) -> Self {
        let (cpu, bus) = load(prog, o);
        Machine { cpu, bus, frame: Frame::new(o.snap.is_some()), script: o.inputs.map(input::Script::load), wav: o.wav.map(Wav::create), bot: o.bot.then(|| bot::Bot::new(o.tower)),
            #[cfg(feature = "port")]
            natives: o.native.then(native::Natives::new),
        }
    }

    /// The driver's work before an instruction: timers, frames, inputs,
    /// interrupts.
    fn pre(&mut self, o: &Opts) {
        tick(&mut self.cpu, &mut self.bus, &mut self.frame);
        let done = frame_end(&mut self.frame, &self.cpu, &self.bus, o);
        if done.is_some() {
            if let Some(w) = self.wav.as_mut() {
                w.add(&mut self.bus);
            }
        }
        apply_inputs(&mut self.script, &mut self.bus, done);
        if let (Some(b), Some(k)) = (self.bot.as_mut(), done) {
            b.frame(&mut self.bus, k);
        }
        self.cpu.check_interrupt(&mut self.bus);
    }

    /// Run one instruction, or (with `rc`, if there is a block at PC and
    /// at least `MAX_BLOCK` instructions are allowed) a recompiled block up
    /// to the driver's next work. Returns the instructions executed.
    fn advance(&mut self, o: &Opts, rc: Option<&recomp::Recomp>, allowed: u64) -> Result<u64, Fault> {
        self.pre(o);
        #[cfg(feature = "port")]
        if let Some((f, n)) = self.natives.as_ref().and_then(|n| n.get(self.cpu.pc).map(|f| (f, n))) {
            native::call(f, n.cycles(f), &mut self.cpu, &mut self.bus);
            return Ok(1);
        }
        if allowed >= recomp::MAX_BLOCK {
            if let Some(r) = rc.filter(|r| r.lookup(self.cpu.pc).is_some()) {
                self.cpu.io_written = false;
                let h = self.bus.horizon().min(self.cpu.next_video_cycle());
                let n = r.run(&mut self.cpu, &mut self.bus, h, allowed);
                return match self.cpu.take_fault() {
                    Some(f) => Err(f),
                    None => Ok(n),
                };
            }
        }
        self.cpu.step(&mut self.bus).map(|_| 1)
    }
}

/// The game's process list (symbols.txt: proc_active, struct proc): id,
/// sleep ticks and resume PC (saved A7) of each process.
fn list_processes(bus: &mut Wolf, frame: u64) {
    let long = |bus: &mut Wolf, a: u32| bus.read_word(a) as u32 | (bus.read_word(a + 16) as u32) << 16;
    println!("processes at frame {frame}:");
    let mut p = long(bus, 0x0106_A0A0);
    let mut n = 0;
    while p != 0 && n < 200 {
        println!("  {p:08X} id {:04X} sleep {:4} resume {:08X}", bus.read_word(p + 0x20), bus.read_word(p + 0x30) as i16, long(bus, p + 0xE0));
        p = long(bus, p);
        n += 1;
    }
}

fn recomp_or_exit(o: &Opts) -> Option<recomp::Recomp> {
    if !o.recomp {
        return None;
    }
    let r = recomp::Recomp::new();
    if r.is_none() {
        eprintln!("--recomp: this build has no recompiled code (make recomp, then rebuild)");
        std::process::exit(1);
    }
    r
}

/// --poke A=V@F[,..]: (frame, pointer or 0, address or offset, value),
/// latest frame first.
pub(crate) fn parse_pokes(o: &Opts) -> Vec<(u64, u32, u32, u16)> {
    let mut pokes: Vec<(u64, u32, u32, u16)> = o.poke.map_or(vec![], |v| {
        v.split(',')
            .map(|p| {
                let (av, f) = p.split_once('@').expect("--poke A=V@F");
                let (a, val) = av.split_once('=').expect("--poke A=V@F");
                let hex = |x: &str| u32::from_str_radix(x.trim_start_matches("0x"), 16).expect("--poke HEX=HEX@DEC");
                let (ptr, a) = match a.strip_prefix('[').and_then(|r| r.split_once("]+")) {
                    Some((ptr, off)) => (hex(ptr) & !15, hex(off)),
                    None => (0, hex(a)),
                };
                (f.parse().expect("--poke A=V@F"), ptr, a, hex(val) as u16)
            })
            .collect()
    });
    pokes.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    pokes
}

/// Apply the pokes whose frame has come (parse_pokes order).
pub(crate) fn apply_pokes(m: &mut Machine, pokes: &mut Vec<(u64, u32, u32, u16)>) {
    while pokes.last().is_some_and(|p| m.frame.count >= p.0) {
        let (f, ptr, a, v) = pokes.pop().unwrap();
        let a = if ptr == 0 {
            a
        } else {
            let i = ((ptr - 0x0100_0000) >> 4) as usize;
            (m.bus.ram[i] as u32 | (m.bus.ram[i + 1] as u32) << 16).wrapping_add(a)
        } & !15;
        // CMOS (1400000-145FFFF) directly, without the write-enable latch.
        match a {
            0x0140_0000..=0x0145_ffff => m.bus.cmos[((a - 0x0140_0000) >> 4) as usize] = v,
            _ => m.bus.ram[((a - 0x0100_0000) >> 4) as usize] = v,
        }
        println!("poke {a:08X}={v:04X} frame {f}");
    }
}

fn run(prog: &str, steps: u64, o: &Opts) -> ExitCode {
    let mut m = Machine::new(prog, o);
    let mut nvram = o.nvram.map(|p| Nvram::new(p, &m.bus));
    // A (one word) or A+N (N words), hex, comma-separated.
    let watch: Vec<u32> = o.watch.map_or(vec![], |v| {
        v.split(',')
            .flat_map(|w| {
                let (a, n) = w.split_once('+').unwrap_or((w, "1"));
                let a = u32::from_str_radix(a.trim_start_matches("0x"), 16).expect("--watch HEX[+N][,..]") & !15;
                (0..n.parse::<u32>().expect("--watch A+N")).map(move |i| a + 16 * i)
            })
            .collect()
    });
    let at: std::collections::HashSet<u32> = o.at.map_or(Default::default(), |v| {
        v.split(',').map(|a| u32::from_str_radix(a.trim_start_matches("0x"), 16).expect("--at HEX[,HEX]")).collect()
    });
    // One bit per program-ROM word executed (--pcs).
    let mut pcs: Option<Vec<u64>> = o.pcs.map(|_| vec![0u64; 0x10_0000 / 64]);
    let mut jumps: Option<std::collections::BTreeMap<(u32, u32), u64>> = o.jumps.map(|_| Default::default());
    let mut pokes = parse_pokes(o);
    #[allow(unused_mut)]
    #[cfg(feature = "port")]
    let mut rcheck = std::env::var_os("UMK3_RENDERCHECK").map(|_| native::RenderCheck::default());
    #[cfg(feature = "port")]
    if rcheck.is_some() {
        m.bus.blit_log = Some(Vec::new());
    }
    #[cfg(not(feature = "port"))]
    let rcheck: Option<()> = None;
    let mut rc = if rcheck.is_none() && pokes.is_empty() && watch.is_empty() && at.is_empty() && pcs.is_none() && jumps.is_none() { recomp_or_exit(o) } else { None };
    // Recompiled blocks chain into each other: drop those a rewrite replaces.
    #[cfg(feature = "port")]
    if let (Some(r), Some(n)) = (rc.as_mut(), m.natives.as_ref()) {
        for pc in n.pcs() {
            r.remove(pc);
        }
    }
    // (CMOS?, word index): CMOS 1400000-145FFFF, else RAM.
    let widx: Vec<(bool, usize)> = watch
        .iter()
        .map(|&a| match a {
            0x0140_0000..=0x0145_ffff => (true, ((a - 0x0140_0000) >> 4) as usize),
            _ => (false, ((a - 0x0100_0000) >> 4) as usize),
        })
        .collect();
    let wread = |bus: &Wolf, (c, i): (bool, usize)| if c { bus.cmos[i] } else { bus.ram[i] };
    let mut wold: Vec<u16> = widx.iter().map(|&w| wread(&m.bus, w)).collect();
    let mut proc_frames: Vec<u64> = o.procs.map_or(vec![], |v| v.split(',').map(|f| f.parse().expect("--procs F[,F..]")).collect());
    proc_frames.sort_unstable();
    proc_frames.reverse();
    // UMK3_BLOCKSTATS: tally block entries and instructions per start PC.
    let mut stats = std::env::var_os("UMK3_BLOCKSTATS").map(|_| std::collections::HashMap::<u32, (u64, u64)>::new());
    let mut n = 0;
    while n < steps {
        let pc = m.cpu.pc;
        if let Some(b) = pcs.as_mut() {
            if pc >= 0xFF80_0000 {
                let w = ((pc - 0xFF80_0000) >> 4) as usize;
                b[w / 64] |= 1 << (w % 64);
            }
        }
        #[cfg(feature = "port")]
        if pc == 0xFF80_49B0 {
            if let Some(r) = rcheck.as_mut() {
                r.frame(&mut m.bus, m.frame.count);
            }
        }
        #[cfg(feature = "port")]
        if pc == 0xFF81_E5E0 {
            if let Some(r) = rcheck.as_mut() {
                r.returned(&m.bus, m.frame.count);
            }
        }
        if at.contains(&pc) {
            let r = &m.cpu.regs;
            println!("at {pc:08X} from {:08X} frame {} a0 {:08X} a8 {:08X} a10 {:08X} a13 {:08X} a3 {:08X} a11 {:08X} a14 {:08X}", m.cpu.ppc, m.frame.count, r[0], r[8], r[10], r[13], r[3], r[11], r[14]);
        }
        match m.advance(o, rc.as_ref(), steps - n) {
            Ok(k) => {
                n += k;
                if let Some(j) = jumps.as_mut() {
                    // EXGPC 012x/013x, JUMP 016x/017x, CALL Rs 092x/093x: the
                    // next PC is the target (interrupts wait for the next step).
                    let site = m.cpu.ppc;
                    let op = m.bus.read_word(site) & 0xFFE0;
                    if site >= 0xFF80_0000 && matches!(op, 0x0120 | 0x0160 | 0x0920) {
                        *j.entry((site, m.cpu.pc)).or_default() += 1;
                    }
                }
                apply_pokes(&mut m, &mut pokes);
                if proc_frames.last().is_some_and(|&f| m.frame.count >= f) {
                    proc_frames.pop();
                    list_processes(&mut m.bus, m.frame.count);
                }
                for (j, &w) in widx.iter().enumerate() {
                    let v = wread(&m.bus, w);
                    if v != wold[j] {
                        // Return address of the innermost CALL: the long at SP.
                        let sp = m.cpu.regs[15] as u32;
                        let ret = m.bus.read_word(sp) as u32 | (m.bus.read_word(sp.wrapping_add(16)) as u32) << 16;
                        println!(
                            "watch {:08X} {:04X}->{:04X} frame {} pc {:08X} ret {ret:08X} a8 {:08X} a13 {:08X}",
                            watch[j], wold[j], v, m.frame.count, m.cpu.ppc, m.cpu.regs[8], m.cpu.regs[13]
                        );
                        wold[j] = v;
                    }
                }
                if let Some(s) = stats.as_mut() {
                    let e = s.entry(pc).or_default();
                    e.0 += 1;
                    e.1 += k;
                }
            }
            Err(f) => {
                println!("stopped after {n} instructions: {f:?}");
                return ExitCode::FAILURE;
            }
        }
    }
    if let (Some(j), Some(path)) = (jumps, o.jumps) {
        let out: String = j.iter().map(|((s, t), c)| format!("{s:08X} {t:08X} {c}\n")).collect();
        std::fs::write(path, out).expect("--jumps FILE");
    }
    if let (Some(b), Some(path)) = (pcs, o.pcs) {
        let mut out = String::new();
        for w in 0..0x10_0000usize {
            if b[w / 64] >> (w % 64) & 1 != 0 {
                out += &format!("{:08X}\n", 0xFF80_0000u32 + (w as u32) * 16);
            }
        }
        std::fs::write(path, out).expect("--pcs FILE");
    }
    if let Some(s) = stats {
        let mut v: Vec<_> = s.into_iter().collect();
        v.sort_by(|a, b| b.1 .1.cmp(&a.1 .1));
        if let Some(path) = std::env::var_os("UMK3_BLOCKSTATS").filter(|p| p.len() > 1) {
            let out: String = v.iter().map(|(pc, (e, k))| format!("{pc:08X} {e} {k}\n")).collect();
            std::fs::write(path, out).expect("UMK3_BLOCKSTATS file");
        }
        println!("hot start PCs (entries, instructions, per entry):");
        for (pc, (e, k)) in v.iter().take(25) {
            println!("  {pc:08X} {e:>9} {k:>10} {:>6.2}", *k as f64 / *e as f64);
        }
    }
    #[cfg(feature = "port")]
    if let Some(r) = rcheck.as_ref() {
        r.report();
    }
    let Machine { cpu, mut bus, mut wav, .. } = m;
    println!("ran {steps} instructions, PC={:08X} cycles={} blits={}", cpu.pc, cpu.cycles, bus.blits);
    let cmds = bus.sound.commands();
    println!(
        "sound commands ({}): {}",
        cmds.len(),
        cmds.iter().take(40).map(|c| format!("{c:02X}")).collect::<Vec<_>>().join(" ")
    );
    if let Some(w) = wav.as_mut() {
        w.add(&mut bus);
        w.finish();
    }
    if let Some(n) = nvram.as_mut() {
        n.save(&bus);
    }
    ExitCode::SUCCESS
}

/// Everything an A/B check compares after a block.
fn ab_state(m: &Machine) -> String {
    let (c, b) = (&m.cpu, &m.bus);
    format!(
        "pc={:08X} st={:08X} cyc={} regs={:08X?} io={:04X?} irq={} blits={} slice={}/{} base={} frame={}",
        c.pc, c.st, c.cycles, c.regs, c.io, b.irq, b.blits, b.slice_cycle, b.slice_target, b.base, m.frame.count
    ) + &match &b.sound {
        wolfunit::Sound::Dcs(d) => format!(" {}", d.ab_state()),
        _ => String::new(),
    }
}

fn hash_words(h: &mut u64, w: &[u16]) {
    for &x in w {
        *h = (*h ^ x as u64).wrapping_mul(0x100_0000_01b3);
    }
}

/// Memory that only gets checked once per frame (too big for every block).
fn ab_mem(m: &Machine) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325;
    hash_words(&mut h, &m.bus.ram);
    hash_words(&mut h, &m.bus.vram);
    hash_words(&mut h, &m.bus.palette);
    hash_words(&mut h, &m.bus.cmos);
    h
}

/// umk3 abcheck: run the recompiled machine and the interpreter side by
/// side; after every block, step the interpreter the same number of
/// instructions and compare the whole CPU and scheduler state.
fn abcheck(prog: &str, steps: u64, o: &Opts) -> ExitCode {
    let Some(rc) = recomp_or_exit(&Opts { recomp: true, ..*o }) else { unreachable!() };
    // The recompiled machine also runs the sound CPU's recompiled code (if
    // the build has it); the other interprets both.
    let mut a = Machine::new(prog, &Opts { recomp: true, ..*o });
    let mut b = Machine::new(prog, &Opts { recomp: false, ..*o });
    let (mut n, mut blocks, mut in_blocks) = (0u64, 0u64, 0u64);
    let mut last_frame = a.frame.count;
    let mut prev = ab_state(&a);
    while n < steps {
        let pc = a.cpu.pc;
        let k = match a.advance(o, Some(&rc), steps - n) {
            Ok(k) => k,
            Err(f) => {
                println!("recompiled machine stopped after {n} instructions: {f:?}");
                return ExitCode::FAILURE;
            }
        };
        let block = rc.lookup(pc).is_some() && steps - n >= recomp::MAX_BLOCK;
        if block {
            blocks += 1;
            in_blocks += k;
        }
        for _ in 0..k {
            if let Err(f) = b.advance(o, None, 1) {
                println!("interpreter stopped after {n} instructions: {f:?}");
                return ExitCode::FAILURE;
            }
        }
        n += k;
        let (sa, sb) = (ab_state(&a), ab_state(&b));
        let mem = a.frame.count != last_frame && ab_mem(&a) != ab_mem(&b);
        if sa != sb || mem {
            println!("MISMATCH after {n} instructions ({k} from {pc:08X}, block={block})");
            println!("  before: {prev}");
            println!("  recomp: {sa}");
            println!("  interp: {sb}");
            if mem {
                println!("  memory differs (ram/vram/palette/cmos)");
            }
            return ExitCode::FAILURE;
        }
        last_frame = a.frame.count;
        prev = sa;
    }
    println!(
        "abcheck: {n} instructions identical; {blocks} blocks ran {in_blocks} instructions ({:.1}%), frames {}",
        100.0 * in_blocks as f64 / n as f64,
        a.frame.count
    );
    ExitCode::SUCCESS
}

/// One MAME trace record: state before executing the instruction at `pc`.
struct Rec {
    pc: u32,
    st: u32,
    regs: [u32; 31],
    /// MAME's total cycle count, if the trace has it.
    cycles: Option<u64>,
    text: String,
}

fn parse(line: &str) -> Option<Rec> {
    let rest = line.strip_prefix("R ")?;
    let (vals, text) = rest.split_once('|')?;
    let v: Vec<u64> = vals.split_whitespace().map(|x| u64::from_str_radix(x, 16).unwrap_or(0)).collect();
    if v.len() != 33 && v.len() != 34 {
        return None;
    }
    let cycles = v.get(33).copied();
    let v: Vec<u32> = v[..33].iter().map(|&x| x as u32).collect();
    let mut regs = [0u32; 31];
    // a0..a14 sp -> regs[0..16]; b0..b14 -> regs[30 - n]
    regs[..16].copy_from_slice(&v[2..18]);
    for n in 0..15 {
        regs[30 - n] = v[18 + n];
    }
    Some(Rec { pc: v[0], st: v[1], regs, cycles, text: text.trim_end().to_string() })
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
    cpu.gfx_split = true;
    if let wolfunit::Sound::Hle(_) = bus.sound {
        bus.dcs_stall = false;
    }
    let mut frame = Frame::new(o.snap.is_some());
    let mut script = o.inputs.map(input::Script::load);
    let reader = BufReader::with_capacity(1 << 20, File::open(trace).unwrap_or_else(|e| panic!("{trace}: {e}")));
    let mut history: VecDeque<String> = VecDeque::with_capacity(40);
    let (mut n, mut syncs, mut irqs) = (0u64, 0u64, 0u64);
    let mut sync_sites: std::collections::BTreeMap<u32, u64> = Default::default();
    let mut irq_counts: std::collections::BTreeMap<&str, u64> = Default::default();
    let mut touched = false;
    let mut last_hw = 0u32;
    let sync_log: u64 = std::env::var("UMK3_SYNCLOG").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
    // Stack pointers of interrupt frames pushed right after an instruction
    // that read unemulated hardware: the ST saved in them is ours, not MAME's.
    let mut tainted_frames: Vec<u32> = vec![];
    let irqlog = std::env::var_os("UMK3_IRQLOG").is_some();
    // MAME's totalcycles minus ours; checked before every instruction.
    let mut cyc_base: Option<i64> = None;
    let mut cyc_sites: std::collections::BTreeMap<u32, (u64, i64)> = Default::default();
    let mut cyc_reported = 0;
    let mut prev_pc = 0u32;
    let mut missed = 0u64;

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

        // Our timers and interrupts.
        tick(&mut cpu, &mut bus, &mut frame);
        let done = frame_end(&mut frame, &cpu, &bus, o);
        apply_inputs(&mut script, &mut bus, done);
        if let Some(v) = cpu.pending_vector() {
            let name = VECTORS.iter().find(|x| x.0 == v).map_or("?", |x| x.1);
            if irqlog {
                eprintln!("IRQ {name} n={n} cyc={} st={:08X}", cpu.cycles, cpu.st);
            }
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
        }

        // MAME took an interrupt we did not? Report, and take it to go on.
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
                    missed += 1;
                    if missed <= 10 {
                        let io = &cpu.io;
                        eprintln!(
                            "MISSED {name} n={n} cyc={} st={:08X} intpend={:04X} intenb={:04X} vcount={}",
                            cpu.cycles, cpu.st, io[18], io[17], io[29]
                        );
                    }
                    cpu.take_interrupt(&mut bus, v);
                    if touched {
                        tainted_frames.push(cpu.regs[15] as u32);
                    }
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
                let c = sync_sites.entry(cpu.ppc).or_default();
                *c += 1;
                if *c == 1 {
                    eprintln!("first sync at {:08X} n={n}: hw {last_hw:08X} (C0000000 = I/O reg or RETI)", cpu.ppc);
                }
                if syncs <= sync_log {
                    eprintln!("SYNC n={n} cyc={} at {:08X} hw {last_hw:08X}: {}", cpu.cycles, cpu.ppc, d.join(", "));
                }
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
                println!("  cycles {} VCOUNT {} next scanline {:?}", cpu.cycles, cpu.io[29], cpu.next_scanline());
                return ExitCode::FAILURE;
            }
        }

        if let Some(mc) = rec.cycles {
            let base = mc as i64 - cpu.cycles as i64;
            match cyc_base {
                None => cyc_base = Some(base),
                Some(b) if b != base => {
                    let e = cyc_sites.entry(prev_pc).or_default();
                    e.0 += 1;
                    e.1 += base - b;
                    if cyc_reported < 20 {
                        cyc_reported += 1;
                        let last = history.back().map_or("", String::as_str);
                        eprintln!("CYCLES n={n} after {last}: MAME {:+} vs ours", base - b);
                    }
                    cyc_base = Some(base);
                }
                _ => {}
            }
        }
        prev_pc = rec.pc;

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
    println!("interrupts MAME took that we did not: {missed}");
    if !cyc_sites.is_empty() {
        let mut top: Vec<_> = cyc_sites.iter().collect();
        top.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
        println!("cycle mismatches (after instruction at, count, MAME minus ours):");
        for (pc, (c, d)) in top.iter().take(15) {
            println!("  {pc:08X}  {c}  {d:+}");
        }
    }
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
    println!("interrupts taken: {irqs} {irq_counts:?}");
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
    let o = Opts {
        cmos: opt("--cmos"),
        gfx: opt("--gfx"),
        snap: opt("--snap"),
        every: opt("--every").map_or(60, |v| v.parse().expect("--every N")),
        dump: opt("--dump").map(|v| v.parse().expect("--dump N")),
        inputs: opt("--inputs"),
        snd: opt("--snd"),
        wav: opt("--wav"),
        nvram: opt("--nvram"),
        pic: opt("--pic"),
        recomp: args.iter().any(|a| a == "--recomp"),
        bot: args.iter().any(|a| a == "--bot"),
        tower: opt("--tower").map_or(0, |v| v.parse().expect("--tower N")),
        native: args.iter().any(|a| a == "--native"),
        watch: opt("--watch"),
        procs: opt("--procs"),
        at: opt("--at"),
        poke: opt("--poke"),
        pcs: opt("--pcs"),
        jumps: opt("--jumps"),
        dsw: opt("--dsw").map(|v| u16::from_str_radix(v.trim_start_matches("0x"), 16).expect("--dsw HEX")),
    };
    match args.get(1).map(String::as_str) {
        Some("run") if args.len() >= 3 => run(&args[2], args.get(3).filter(|s| !s.starts_with("--")).map_or(1_000_000, |s| s.parse().unwrap()), &o),
        Some("abcheck") if args.len() >= 3 => abcheck(&args[2], args.get(3).filter(|s| !s.starts_with("--")).map_or(1_000_000, |s| s.parse().unwrap()), &o),
        #[cfg(feature = "port")]
        Some("natcheck") if args.len() >= 3 => native::natcheck(&args[2], args.get(3).filter(|s| !s.starts_with("--")).map_or(1_000_000, |s| s.parse().unwrap()), &o),
        #[cfg(feature = "port")]
        Some("dcscheck") if args.len() >= 4 => dcscheck::dcscheck(&args[2], &args[3], &args),
        Some("compare") if args.len() >= 4 => compare(&args[2], &args[3], max, &o),
        #[cfg(feature = "window")]
        Some("play") if args.len() >= 3 => play::play(&args[2], &o, opt("--record"), args.iter().any(|a| a == "--fast")),
        _ => {
            eprintln!(
                "usage: umk3 run PROG.bin [STEPS] [--cmos F] [--gfx F] [--inputs F] [--snap DIR [--every N]]\n\
                 \x20      umk3 abcheck PROG.bin [STEPS] [run options]   (recompiled vs interpreted, lockstep)\n\
                 \x20      umk3 dcscheck SND.bin LATCHLOG [--phase N] [--wav OUT]   (native sound board vs interpreter)\n\
                 \x20      umk3 compare PROG.bin TRACE [--max N] [--cmos F] [--gfx F] [--inputs F]\n\
                 \x20      umk3 play PROG.bin --gfx F [--snd F] [--cmos F] [--nvram F] [--inputs F | --record F] [--fast] [--recomp]\n\
                 \x20      (--snd F: sound ROM image; run also takes --bot [--tower N], --wav OUT, --watch ADDR[+N][,..], --procs FRAME[,..], --at ADDR[,..], --poke A=V@F[,..], --pcs OUT, --jumps OUT, --dsw HEX)"
            );
            ExitCode::FAILURE
        }
    }
}

