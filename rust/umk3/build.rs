// Builds in the recompiled main-CPU code (build/recomp/blocks.rs, made by
// rust/recomp from the ROM) when it is there.
use std::path::Path;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(recomp)");
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/recomp");
    let blocks = dir.join("blocks.rs");
    println!("cargo:rerun-if-changed={}", blocks.display());
    if blocks.exists() {
        println!("cargo:rustc-cfg=recomp");
        println!("cargo:rustc-env=UMK3_RECOMP_BLOCKS={}", blocks.canonicalize().unwrap().display());
    }
    // And the recompiled sound-CPU code (build/adsp_recomp/blocks.rs, made by
    // a UMK3_ADSPGEN run).
    println!("cargo::rustc-check-cfg=cfg(adsp_recomp)");
    let blocks = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/adsp_recomp/blocks.rs");
    println!("cargo:rerun-if-changed={}", blocks.display());
    if blocks.exists() {
        println!("cargo:rustc-cfg=adsp_recomp");
        println!("cargo:rustc-env=UMK3_ADSP_BLOCKS={}", blocks.canonicalize().unwrap().display());
    }
}
