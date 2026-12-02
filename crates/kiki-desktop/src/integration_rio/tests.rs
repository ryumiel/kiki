use super::*;
use windows::Win32::Foundation::ERROR_PIPE_BUSY;

#[tokio::test]
async fn voice_probe_returns_busy_before_a_later_missing_pipe() {
    let mut errors = [ERROR_PIPE_BUSY, ERROR_FILE_NOT_FOUND].into_iter();
    let mut open = || {
        let error = errors.next().expect("one pipe open per voice probe");
        Err(io::Error::from_raw_os_error(error.0 as i32))
    };

    let busy = connect_voice_with(&mut open).await.unwrap_err();
    assert_eq!(busy.kind(), io::ErrorKind::Other);
    assert_eq!(
        busy.get_ref()
            .and_then(|source| source.downcast_ref::<io::Error>())
            .and_then(io::Error::raw_os_error),
        Some(ERROR_PIPE_BUSY.0 as i32)
    );
    let missing = connect_voice_with(&mut open).await.unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
}

#[test]
fn stop_dialog_lists_the_selected_instance_and_sanitizes_roster_labels() {
    let ready = serde_json::from_value(serde_json::json!({
        "type": "status",
        "version": 1,
        "instance": "rio-instance",
        "state": "ready",
        "address": "127.0.0.1:17202",
        "listen": "127.0.0.1:17202",
        "provider": "deterministic",
        "roster": "standalone",
        "revision": "1",
        "clients": [{"id": "device-1", "label": "Flight\nPC"}],
        "impact": "Stopping Rio ends the conversation for everyone."
    }))
    .unwrap();
    let text = stop_text(&ready);
    assert!(text.contains("Stopping Rio ends the conversation for everyone."));
    assert!(text.contains("Connected clients:\nFlight�PC (device-1)"));
    assert!(text.contains("Instance: rio-instance"));
}
