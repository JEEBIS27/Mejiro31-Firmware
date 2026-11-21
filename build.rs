use std::{env, fs, path::PathBuf};

fn main() {
    let target = env::var("TARGET").unwrap();
    let mut cc = cc::Build::new();
    cc.define(
        "MJI_EN_PROFILE",
        if env::var_os("CARGO_FEATURE_EN_PROFILE").is_some() {
            "1"
        } else {
            "0"
        },
    );
    cc.define(
        "MJI_MAC_DEFAULT",
        if env::var_os("CARGO_FEATURE_MAC_HOST").is_some() {
            "1"
        } else {
            "0"
        },
    );
    cc.std("c11")
        .files([
            "core/mejiro_input.c",
            "core/mejiro_layout.c",
            "core/bridge.c",
            "core/steno.c",
        ])
        .include("core");
    if target == "thumbv6m-none-eabi" {
        cc.flag("-ffreestanding")
            .flag("-fno-jump-tables")
            .include("core/freestanding");
        let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        fs::copy("memory.x", out.join("memory.x")).unwrap();
        println!("cargo:rustc-link-search={}", out.display());
        println!("cargo:rerun-if-changed=memory.x");
    }
    cc.compile("mejiro_input");
    println!("cargo:rerun-if-changed=core");
}
