//! The recompiled main-CPU code (rust/recomp; built in when
//! build/recomp/blocks.rs exists): blocks of straight-line code, looked up
//! by start address.

#[cfg(recomp)]
mod generated {
    include!(env!("UMK3_RECOMP_BLOCKS"));
}

#[cfg(recomp)]
pub use generated::Block;
#[cfg(not(recomp))]
pub type Block = fn(&mut tms34010::Cpu, &mut crate::wolfunit::Wolf, u64) -> u32;

const ROM_BASE: u32 = 0xff80_0000;

pub struct Recomp {
    /// By (PC - ROM base) / 16.
    table: Vec<Option<Block>>,
}

impl Recomp {
    /// None if this build has no recompiled code.
    pub fn new() -> Option<Self> {
        #[cfg(recomp)]
        {
            let mut table = vec![None; 0x80_0000 / 16];
            for &(pc, b) in generated::BLOCKS {
                table[((pc - ROM_BASE) >> 4) as usize] = Some(b);
            }
            Some(Recomp { table })
        }
        #[cfg(not(recomp))]
        None
    }

    /// Leave the block at `pc` to the driver.
    #[allow(dead_code)]
    pub fn remove(&mut self, pc: u32) {
        if pc >= ROM_BASE {
            self.table[((pc - ROM_BASE) >> 4) as usize] = None;
        }
    }

    pub fn lookup(&self, pc: u32) -> Option<Block> {
        if pc < ROM_BASE {
            return None;
        }
        self.table[((pc - ROM_BASE) >> 4) as usize]
    }
}

/// Set in a block's return value when its last instruction changed ST.
const NO_CHAIN: u32 = 1 << 31;

impl Recomp {
    /// Run the block at PC and the blocks after it, for as long as nothing
    /// needs the driver: below the horizon `h`, no I/O register written,
    /// no synchronize, no ST change (interrupt check), no fault, and at
    /// least `MAX_BLOCK` of `allowed` instructions left. Between two
    /// instructions inside a block the same conditions hold, so chaining
    /// is the same as returning to the driver, whose work would be a no-op.
    /// Returns the instructions executed (0 if there is no block at PC).
    pub fn run(&self, cpu: &mut tms34010::Cpu, bus: &mut crate::wolfunit::Wolf, h: u64, allowed: u64) -> u64 {
        let mut n = 0u64;
        while let Some(b) = self.lookup(cpu.pc) {
            let r = b(cpu, bus, h);
            n += (r & !NO_CHAIN) as u64;
            if r & NO_CHAIN != 0
                || cpu.cycles >= h
                || cpu.io_written
                || bus.sync_at.is_some()
                || cpu.has_fault()
                || allowed - n < MAX_BLOCK
            {
                break;
            }
        }
        n
    }
}

pub const MAX_BLOCK: u64 = 256;
