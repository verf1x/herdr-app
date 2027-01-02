fn main() {
    const SOURCES: &[&str] = &["src/kin/memory/ports/macos.c", "src/kin/orphan/macos.c"];
    for source in SOURCES {
        println!("cargo:rerun-if-changed={source}");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new().files(SOURCES).compile("native_process");
    }
}
