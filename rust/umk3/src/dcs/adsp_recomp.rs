//! Recompiled sound-CPU code: the DCS program's blocks as Rust, each
//! instruction the interpreter's own `Adsp::exec` with a constant opcode.
//!
//! The program lives in RAM (booted from the sound ROM), so the code is made
//! from a run: `UMK3_ADSPGEN=DIR umk3 run ... --snd F` records which
//! addresses executed and every non-sequential PC, and at exit writes
//! DIR/blocks.rs from the program RAM as it is then (`make adsprecomp`).
//! Generated code is derived from the ROM: it stays in build/.
//!
//! Each block keeps the words it was made from. A write to a covered
//! program address bumps an epoch, and a block checks its words again before
//! its next run and is skipped (interpreter) if they differ; the write also
//! sets `Board::code_written`, which ends the running block after that
//! instruction.
//!
//! A block runs instructions while each one is straight-line and needs
//! nothing from `run_slice`: it stops after an instruction that left the
//! next PC elsewhere (jump, call, return, loop end, interrupt), raised a board
//! event, aborted the slice, jumped back a short way (spin-loop check) or
//! leaves at most one cycle in the slice. That last instruction is left
//! for `run_slice` to finish (events, abort, cycle counts) as it would
//! after an interpreted step. A block whose last instruction goes back to
//! its start (a DO loop's end, or a jump that is not a spin-loop
//! candidate) runs again inside the function under the same conditions.

use super::*;
use std::fmt::Write as _;

pub type Block = fn(&mut Adsp, &mut Board);

#[cfg(adsp_recomp)]
mod generated {
    use super::*;
    include!(env!("UMK3_ADSP_BLOCKS"));
}

/// Longest block (instructions).
const MAX_BLOCK: usize = 48;

pub(super) struct Recomp {
    blocks: &'static [(u16, &'static [u32], Block)],
    /// By program address: the first block starting there + 1, or 0.
    /// Blocks are sorted by start; one start can have several versions
    /// (the program differs between boots), tried in order.
    index: Vec<u32>,
    /// Program addresses some block was made from.
    covered: Vec<bool>,
    /// Bumped on a write to a covered address.
    epoch: u32,
    /// Per block: the epoch its words were last checked at, and the result.
    checked: Vec<(u32, bool)>,
    /// Statistics: block runs, interpreted steps.
    pub runs: u64,
    pub misses: u64,
    /// Per block runs, and interpreted steps per address (UMK3_ADSPPROF).
    pub per_block: Vec<u64>,
    pub per_miss: Vec<u64>,
    stats: bool,
}

impl Recomp {
    /// The most-run blocks and most-interpreted addresses.
    pub fn report(&self) {
        let mut v: Vec<_> = self.per_block.iter().enumerate().filter(|x| *x.1 > 0).collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        for (i, n) in v.iter().take(15) {
            let (s, w, _) = self.blocks[*i];
            eprintln!("  block {s:04X} len {:2}: {n} runs", w.len());
        }
        let (mut cov, mut unc) = (0u64, 0u64);
        for (a, &n) in self.per_miss.iter().enumerate() {
            if self.covered[a] { cov += n } else { unc += n }
        }
        eprintln!("  epoch {} (covered writes and boots)", self.epoch);
        eprintln!("  interpreted steps: {cov} inside blocks (mid-block, or a block whose words differ), {unc} outside any block");
        let mut v: Vec<_> = self.per_miss.iter().enumerate().filter(|x| *x.1 > 0).collect();
        v.sort_by(|a, b| b.1.cmp(a.1));
        for (a, n) in v.iter().take(10) {
            eprintln!("  interpreted at {a:04X}: {n}");
        }
    }

    /// None if this build has no recompiled sound code.
    pub fn new() -> Option<Self> {
        #[cfg(adsp_recomp)]
        {
            let blocks = generated::BLOCKS;
            let mut index = vec![0; 0x4000];
            let mut covered = vec![false; 0x4000];
            for (i, &(start, words, _)) in blocks.iter().enumerate().rev() {
                index[start as usize] = i as u32 + 1;
                for k in 0..words.len() {
                    covered[start as usize + k] = true;
                }
            }
            Some(Recomp { blocks, index, covered, epoch: 0, checked: vec![(u32::MAX, false); blocks.len()], runs: 0, misses: 0, per_block: vec![0; blocks.len()], per_miss: vec![0; 0x4000], stats: std::env::var_os("UMK3_ADSPPROF").is_some() })
        }
        #[cfg(not(adsp_recomp))]
        None
    }

    /// A program word at `a` was (or may have been) written. True if some
    /// block was made from it.
    #[inline]
    pub fn wrote(&mut self, a: usize) -> bool {
        let c = self.covered[a & 0x3fff];
        if c {
            self.epoch = self.epoch.wrapping_add(1);
        }
        c
    }

    /// All of program memory may have changed (boot).
    pub fn wrote_all(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }
}

fn pm_word(internal: &[u32], external: &[u32], a: usize) -> Option<u32> {
    match a {
        0x0000..=0x03ff => Some(internal[a]),
        0x0800..=0x1fff => Some(external[a - 0x800]),
        _ => None,
    }
}

impl Board {
    /// `Bus::run_block`: the block at the CPU's PC, if there is a valid one.
    #[inline]
    pub(super) fn run_recomp(&mut self, cpu: &mut Adsp) -> bool {
        let Board { rc, internal_pm, external_pm, .. } = self;
        let Some(rc) = rc.as_mut() else { return false };
        let pc = cpu.pc as usize;
        let i = if pc < 0x4000 { rc.index[pc] } else { 0 };
        if i == 0 {
            if rc.stats {
                rc.misses += 1;
                rc.per_miss[pc & 0x3fff] += 1;
            }
            return false;
        }
        let mut i = i as usize - 1;
        let f = loop {
            let (start, words, f) = rc.blocks[i];
            if start as usize != pc {
                if rc.stats {
                    rc.misses += 1;
                    rc.per_miss[pc] += 1;
                }
                return false;
            }
            if rc.checked[i].0 != rc.epoch {
                let ok = words.iter().enumerate().all(|(k, &w)| pm_word(internal_pm, external_pm, pc + k) == Some(w));
                rc.checked[i] = (rc.epoch, ok);
            }
            if rc.checked[i].1 {
                break f;
            }
            i += 1;
            if i == rc.blocks.len() {
                if rc.stats {
                    rc.misses += 1;
                    rc.per_miss[pc] += 1;
                }
                return false;
            }
        };
        if rc.stats {
            rc.runs += 1;
            rc.per_block[i] += 1;
        }
        self.code_written = false;
        // Blocks clear it only before a conditional jump, and end after one
        // that set it.
        cpu.jumped_back = false;
        f(cpu, self);
        true
    }
}

/// What a run records for generating code.
pub(super) struct Discover {
    /// Versions of the program: program memory as it was when that version
    /// started executing, and the addresses executed in it. A new version
    /// starts when an instruction executes whose word differs from the
    /// current version's.
    versions: Vec<(Vec<Option<u32>>, Vec<bool>)>,
    /// PCs reached other than by falling through from the previous address.
    pub targets: Vec<bool>,
}

impl Discover {
    pub fn new() -> Self {
        Discover { versions: vec![], targets: vec![false; 0x4000] }
    }

    /// After an interpreted instruction.
    #[inline]
    pub fn note(&mut self, cpu: &Adsp, board: &Board) {
        let a = (cpu.ppc & 0x3fff) as usize;
        let word = pm_word(&board.internal_pm, &board.external_pm, a);
        if self.versions.last().map_or(true, |v| v.0[a] != word) {
            let image = (0..0x4000).map(|a| pm_word(&board.internal_pm, &board.external_pm, a)).collect();
            self.versions.push((image, vec![false; 0x4000]));
        }
        self.versions.last_mut().unwrap().1[a] = true;
        if cpu.pc != cpu.ppc + 1 {
            self.targets[(cpu.pc & 0x3fff) as usize] = true;
        }
    }

    /// Write DIR/blocks.rs: the blocks of every version, duplicates once.
    pub fn generate(&self, dir: &str) {
        let mut all: std::collections::BTreeSet<(usize, Vec<u32>)> = Default::default();
        for (image, executed) in &self.versions {
            let ok = |a: usize| a < 0x4000 && executed[a] && image[a].is_some();
            for s in 0..0x4000 {
                if !ok(s) || (s > 0 && ok(s - 1) && !self.targets[s]) {
                    continue;
                }
                // A block: from a start up to the next start, a gap, or MAX_BLOCK.
                let mut words = vec![];
                let mut a = s;
                while ok(a) && words.len() < MAX_BLOCK && (a == s || !self.targets[a]) {
                    words.push(image[a].unwrap());
                    a += 1;
                }
                all.insert((s, words));
            }
        }
        let mut src = String::from(
            "// Generated by umk3 (UMK3_ADSPGEN) from the DCS program RAM. Do not edit; do not commit.\n\n",
        );
        let mut table = String::from("pub static BLOCKS: &[(u16, &[u32], Block)] = &[\n");
        let (mut nblocks, mut ninsns) = (0, 0);
        let mut last = usize::MAX;
        let mut variant = 0;
        for (s, words) in &all {
            let s = *s;
            variant = if s == last { variant + 1 } else { 0 };
            last = s;
            let name = format!("b_{s:04x}_{variant}");
            let mut body = String::new();
            // The conditions under which the next instruction may run here.
            // Only a conditional jump (opcodes 18-1B) sets `jumped_back`.
            let go = |next: usize, jump: bool| {
                format!(
                    "cpu.pc == 0x{next:04X}{} && cpu.events.is_empty() && !bus.timers.abort && !bus.code_written && cpu.icount > 1",
                    if jump { " && !cpu.jumped_back" } else { "" }
                )
            };
            for (k, w) in words.iter().enumerate() {
                let a = s + k;
                let jump = (0x18..=0x1b).contains(&(w >> 16));
                let clear = if jump { " cpu.jumped_back = false;" } else { "" };
                let _ = writeln!(body, "        cpu.ppc = 0x{a:04X}; bus.now = cpu.cycles;{clear} cpu.exec(bus, 0x{w:06X});");
                let next = if k + 1 < words.len() { a + 1 } else { s };
                let _ = writeln!(body, "        if !({}) {{ return; }}\n        cpu.icount -= 1; cpu.cycles += 1;", go(next, jump));
            }
            let _ = writeln!(src, "pub fn {name}(cpu: &mut Adsp, bus: &mut Board) {{\n    loop {{\n{body}    }}\n}}\n");
            let ws: Vec<String> = words.iter().map(|w| format!("0x{w:06X}")).collect();
            let _ = writeln!(table, "    (0x{s:04X}, &[{}], {name}),", ws.join(", "));
            nblocks += 1;
            ninsns += words.len();
        }
        table += "];\n";
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{dir}: {e}"));
        let path = format!("{dir}/blocks.rs");
        std::fs::write(&path, src + &table).unwrap_or_else(|e| panic!("{path}: {e}"));
        eprintln!("wrote {path}: {nblocks} blocks, {ninsns} instructions, {} program versions", self.versions.len());
    }
}
