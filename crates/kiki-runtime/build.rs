fn main() {
    println!("cargo::rustc-check-cfg=cfg(kiki_cli_readiness)");
    println!("cargo::rerun-if-env-changed=KIKI_BUILD_CLI_READINESS");
    if std::env::var("KIKI_BUILD_CLI_READINESS").as_deref() == Ok("1") {
        println!("cargo::rustc-cfg=kiki_cli_readiness");
    }
}
