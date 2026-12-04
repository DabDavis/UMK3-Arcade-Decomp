//! Static recompiler for UMK3's main CPU code: TMS34010 instructions to Rust.
//!
//!   recomp ROM FLOW_ASM TABLE OUTDIR
//!
//! ROM is the 1 MiB program image (tools/prep_rom.py), FLOW_ASM the
//! code-following listing (tools/flow.py: which addresses are code, and the
//! labels), TABLE the disassembly table (instruction sizes). Writes Rust
//! source to OUTDIR (blocks.rs and its parts), which `umk3` builds in when
//! it is there (see rust/umk3/build.rs). The output is derived from the ROM:
//! keep it out of git.
//!
//! Each block is straight-line code: it starts at a label or after an
//! instruction that ends a block, and runs to the first instruction that
//! changes PC or ST (a jump, call, return, DSJ, interrupt enable...), which
//! it includes. Instructions are calls to the interpreter's own `x_*`
//! methods with the opcode as a constant, so the semantics (and cycle
//! counts) are the interpreter's. Between instructions a block returns to
//! the driver when the cycle count reaches the driver's horizon (the next
//! moment the driver has work: a timeslice end, a scanline, a blit done...),
//! an I/O register was written, or the board needs to synchronize; it never
//! changes PC on the way out, so an interrupt taken inside an instruction
//! stands. The graphics instructions, TRAP and illegal opcodes are left to
//! the interpreter.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;
use tms34010::{Cpu, Op};

const ROM_BASE: u32 = 0xff80_0000;
/// Longest block (instructions).
const MAX_BLOCK: usize = 256;
/// Blocks per generated source file.
const PER_PART: usize = 400;

/// After these the next PC is not the next instruction's, or ST changed.
const ENDERS: &[&str] = &[
    "x_jcc", "x_call", "x_callr", "x_calla", "x_dsj", "x_dsjs", "x_exgpc", "x_jump", "x_popst", "x_putst", "x_reti",
    "x_rets", "x_eint", "x_dint",
];
/// Left to the interpreter.
/// Enders that change ST (IE): the driver must check interrupts after them,
/// so the block's return value has `NO_CHAIN` set.
const ST_ENDERS: &[&str] = &["x_popst", "x_putst", "x_reti", "x_eint", "x_dint"];
const NO_CHAIN: u32 = 1 << 31;
const INTERP: &[&str] = &["x_fill_l", "x_trap", "x_illop", "x_unimpl"];

struct Insn {
    addr: u32,
    words: u32,
    op: u16,
    kind: Op,
    b: bool,
    method: &'static str,
    text: String,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        eprintln!("usage: recomp ROM FLOW_ASM TABLE OUTDIR");
        std::process::exit(2);
    }
    let rom = std::fs::read(&args[1]).expect("ROM");
    let word = |a: u32| {
        let i = ((a - ROM_BASE) >> 4) as usize * 2;
        u16::from_le_bytes([rom[i], rom[i + 1]])
    };

    // instruction sizes
    let mut size: BTreeMap<u32, u32> = BTreeMap::new();
    for l in std::fs::read_to_string(&args[3]).expect("TABLE").lines() {
        let mut f = l.split('\t');
        if let (Some(a), Some(bits)) = (f.next(), f.next()) {
            if let (Ok(a), Ok(bits)) = (u32::from_str_radix(a, 16), bits.parse::<u32>()) {
                size.insert(a, bits / 16);
            }
        }
    }

    // code addresses and block starts from the listing
    let mut code: BTreeMap<u32, String> = BTreeMap::new();
    let mut starts: BTreeSet<u32> = BTreeSet::new();
    let mut label_pending = false;
    let mut after_data = true;
    for l in std::fs::read_to_string(&args[2]).expect("FLOW_ASM").lines() {
        if l.starts_with(';') || l.trim().is_empty() {
            continue;
        }
        let is_addr = l.len() > 9 && l.as_bytes()[8] == b':' && l[..8].chars().all(|c| c.is_ascii_hexdigit());
        if !is_addr {
            if l.split(';').next().unwrap().trim_end().ends_with(':') {
                label_pending = true;
            }
            continue;
        }
        let a = u32::from_str_radix(&l[..8], 16).unwrap();
        let text = l[9..].trim().to_string();
        if text.starts_with("DW") {
            after_data = true;
            label_pending = false;
            continue;
        }
        if label_pending || after_data {
            starts.insert(a);
        }
        label_pending = false;
        after_data = false;
        code.insert(a, text);
    }

    let decode = |a: u32| -> Insn {
        let op = word(a);
        let (kind, b) = Cpu::decode(op);
        Insn { addr: a, words: *size.get(&a).unwrap_or(&1), op, kind, b, method: Cpu::method_name(kind), text: code[&a].clone() }
    };
    // also start a block after every block-ending instruction
    for (&a, _) in &code {
        let i = decode(a);
        if ENDERS.contains(&i.method) || INTERP.contains(&i.method) {
            starts.insert(a + 16 * i.words);
        }
    }

    let out = Path::new(&args[4]);
    std::fs::create_dir_all(out).expect("OUTDIR");
    let out = out.canonicalize().unwrap();
    let mut blocks: Vec<(u32, String, usize)> = vec![];
    for &s in &starts {
        let mut body = String::new();
        let mut n = 0;
        let mut a = s;
        let mut st_end = false;
        while code.contains_key(&a) && n < MAX_BLOCK {
            let i = decode(a);
            if INTERP.contains(&i.method) {
                break;
            }
            let next = a + 16 * i.words;
            if n > 0 {
                let _ = writeln!(body, "    if cpu.cycles >= h || cpu.io_written || bus.sync_at.is_some() {{ return {n}; }}");
            }
            let _ = writeln!(body, "    // {:08X}: {}", i.addr, i.text);
            let _ = writeln!(body, "    cpu.ppc = 0x{:08X}; cpu.pc = 0x{:08X}; bus.now = cpu.cycles;", i.addr, i.addr + 16);
            if i.method == "x_jcc" {
                let _ = writeln!(body, "    cpu.x_jcc(bus, Op::{:?}, 0x{:04X});", i.kind, i.op);
            } else {
                let _ = writeln!(body, "    cpu.{}(bus, Op::{:?}, {}, 0x{:04X});", i.method, i.kind, i.b, i.op);
            }
            let _ = writeln!(body, "    cpu.cycles += bus.take_stall();");
            n += 1;
            if ENDERS.contains(&i.method) {
                st_end = ST_ENDERS.contains(&i.method);
                break;
            }
            a = next;
        }
        if n > 0 {
            if st_end {
                let _ = writeln!(body, "    {n} | 0x{NO_CHAIN:08X}");
            } else {
                let _ = writeln!(body, "    {n}");
            }
            blocks.push((s, body, n));
        }
    }

    let mut top = String::from(
        "// Generated by rust/recomp from the UMK3 program ROM. Do not edit; do not commit.\n\
         use crate::wolfunit::Wolf;\nuse tms34010::{Bus, Cpu, Op};\n\n\
         /// A block: runs from its start while the cycle count is below the\n\
         /// horizon; returns the instructions it executed, with bit 31 set\n\
         /// if it ended with an instruction that changed ST.\n\
         pub type Block = fn(&mut Cpu, &mut Wolf, u64) -> u32;\n\n",
    );
    let mut table = String::from("pub static BLOCKS: &[(u32, Block)] = &[\n");
    for (p, chunk) in blocks.chunks(PER_PART).enumerate() {
        let mut src = String::from("#![allow(unused_imports, unused_variables)]\nuse super::*;\n\n");
        for (s, body, _) in chunk {
            let _ = writeln!(src, "pub fn b_{s:08x}(cpu: &mut Cpu, bus: &mut Wolf, h: u64) -> u32 {{\n{body}}}\n");
            let _ = writeln!(table, "    (0x{s:08X}, p{p:03}::b_{s:08x}),");
        }
        let name = format!("p{p:03}.rs");
        std::fs::write(out.join(&name), src).unwrap();
        let _ = writeln!(top, "#[path = \"{}\"]\nmod p{p:03};", out.join(&name).display());
    }
    table.push_str("];\n");
    top.push('\n');
    top.push_str(&table);
    std::fs::write(out.join("blocks.rs"), top).unwrap();
    let insns: usize = blocks.iter().map(|b| b.2).sum();
    eprintln!("{} blocks, {} instructions ({} code instructions in the listing)", blocks.len(), insns, code.len());
}
