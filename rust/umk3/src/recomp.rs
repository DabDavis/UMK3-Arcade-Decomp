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

    pub fn lookup(&self, pc: u32) -> Option<Block> {
        if pc < ROM_BASE {
            return None;
        }
        self.table[((pc - ROM_BASE) >> 4) as usize]
    }
}
