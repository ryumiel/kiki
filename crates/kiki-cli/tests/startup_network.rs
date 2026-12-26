//! Exercise standalone startup with an isolated process environment.
use kiki_runtime::configuration::ConfigurationOwner;
use kiki_test_util::env::EnvVarGuard;
use std::net::TcpListener;

#[path = "support/configuration.rs"]
mod configuration;

#[tokio::test]
#[serial_test::serial]
async fn standalone_resolves_network_under_configuration_ownership() {
    let root = configuration::storage_test_directory();
    let path = root.path().canonicalize().unwrap();
    let _data = EnvVarGuard::set("KIKI_DATA_DIR", path.to_str().unwrap());
    let _log = EnvVarGuard::unset("KIKI_LOG_DIR");
    // Stop at the first bind, before starting any Core tasks.
    let occupied = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = occupied.local_addr().unwrap().port();
    let _host = EnvVarGuard::set("CORE_BIND_ADDR", "127.0.0.1");
    let _port = EnvVarGuard::set("CORE_WS_PORT", &port.to_string());

    let mut resolved = false;
    let error = kiki_runtime::runtime::run(|| {
        assert!(matches!(ConfigurationOwner::open(&path), Err(e) if e.code == "busy"));
        resolved = true;
        kiki_core::bootstrap::resolve_network_config()
    })
    .await
    .unwrap_err();
    assert!(resolved);
    assert_eq!(
        error.to_string(),
        "could not bind the Core control listener"
    );
    ConfigurationOwner::open(&path).expect("startup failure should release ownership");
}
