fn main() {
    println!("cargo:rustc-check-cfg=cfg(bundled_boolector)");
    println!("cargo:rerun-if-env-changed=BOOLECTOR_NO_VENDOR");
    #[cfg(feature = "vendor-lgl")]
    if std::env::var("BOOLECTOR_NO_VENDOR").map_or(true, |v| v == "0") {
        build_native();
        return;
    }
    println!("cargo:rustc-link-lib=boolector");
}

#[cfg(feature = "vendor-lgl")]
fn build_native() {
    println!("cargo:rustc-cfg=bundled_boolector");
    let mut build = cc::Build::new();
    // Honor size-focused Cargo profiles, keeping the solver optimized in debug.
    if !matches!(std::env::var("OPT_LEVEL").as_deref(), Ok("s" | "z")) {
        build.opt_level(3);
    }
    build.std("gnu99").debug(false).warnings(false);
    for flag in [
        "NDEBUG",
        "NBTORLOG",
        "BTOR_HAVE_SIGNALS",
        "BTOR_HAVE_PTHREADS",
        "BTOR_USE_LINGELING",
        "NLGLOG",
        "NCHKSOL",
        "NLGLDRUPLIG",
        "NLGLYALSAT",
        "NLGLFILES",
        "NLGLDEMA",
    ] {
        build.define(flag, None);
    }
    for dir in ["boolector/src", "lingeling", "btor2tools"] {
        println!("cargo:rerun-if-changed={dir}");
        build.include(dir);
    }
    build.include("btor2tools/btor2parser");
    let mut sources = Vec::new();
    for dir in [
        "boolector/src",
        "boolector/src/dumper",
        "boolector/src/parser",
        "boolector/src/preprocess",
        "boolector/src/sat",
        "boolector/src/utils",
        "lingeling",
        "btor2tools/btor2parser",
    ] {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "c") {
                sources.push(path);
            }
        }
    }
    sources.sort();
    build.files(sources).compile("boolector");
    println!("cargo:rustc-link-lib=m");
    println!("cargo:include={}/boolector/src", env!("CARGO_MANIFEST_DIR"));
    println!("cargo:root={}", std::env::var("OUT_DIR").unwrap());
}
