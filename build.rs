fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/popup/mac.m");
        cc::Build::new()
            .file("src/popup/mac.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("asqu_dialog");
        for framework in ["AppKit", "LocalAuthentication", "CoreGraphics", "Foundation"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
