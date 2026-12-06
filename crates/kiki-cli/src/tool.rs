use clap::Subcommand;
use serde_json::{json, Value};

use crate::http_client::CoreClient;

#[derive(Debug, Subcommand)]
pub enum ToolAction {
    /// Print the currently available tools and their argument schemas as JSON
    List,
    /// Invoke a currently available tool
    Call {
        /// Tool name from `tool list`
        name: String,
        /// Tool arguments as a JSON object
        #[arg(long, default_value = "{}")]
        args: String,
    },
}

pub fn run(client: &CoreClient, action: ToolAction) -> anyhow::Result<()> {
    let result = match action {
        ToolAction::List => client.tool_request("GET", "/v1/tools", None)?,
        ToolAction::Call { name, args } => call(client, &name, &args)?,
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}

fn call(client: &CoreClient, name: &str, args: &str) -> anyhow::Result<Value> {
    let arguments: Value = serde_json::from_str(args)
        .map_err(|error| anyhow::anyhow!("--args must be a JSON object: {error}"))?;
    if !arguments.is_object() {
        anyhow::bail!("--args must be a JSON object");
    }
    let catalog = client.tool_request("GET", "/v1/tools", None)?;
    let tools = catalog["tools"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Core returned an invalid tool catalog"))?;
    if !tools.iter().any(|tool| tool["id"] == name) {
        anyhow::bail!("Tool '{name}' is not available for the current Core context");
    }
    let binding = catalog
        .get("binding")
        .filter(|binding| !binding.is_null())
        .ok_or_else(|| anyhow::anyhow!("Core did not provide a current tool binding"))?;
    client.tool_request(
        "POST",
        "/v1/tools/call",
        Some(&json!({
            "name": name,
            "arguments": arguments,
            "binding": binding
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn request(stream: &mut TcpStream) -> (String, Value) {
        let mut bytes = Vec::new();
        let mut chunk = [0; 4096];
        loop {
            let read = stream.read(&mut chunk).unwrap();
            assert!(read > 0, "request ended before headers");
            bytes.extend_from_slice(&chunk[..read]);
            if bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        let headers = String::from_utf8(bytes[..end].to_vec()).unwrap();
        let length = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().unwrap())
            })
            .unwrap_or(0);
        while bytes.len() - end < length {
            let read = stream.read(&mut chunk).unwrap();
            assert!(read > 0);
            bytes.extend_from_slice(&chunk[..read]);
        }
        let body = if length == 0 {
            Value::Null
        } else {
            serde_json::from_slice(&bytes[end..end + length]).unwrap()
        };
        (headers, body)
    }

    fn respond(stream: &mut TcpStream, status: &str, body: &str) {
        write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    }

    #[test]
    fn call_uses_catalog_binding_and_sends_arguments_once() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            let (headers, _) = request(&mut first);
            assert!(headers.starts_with("GET /v1/tools "));
            assert!(headers
                .to_lowercase()
                .contains("authorization: bearer test-token"));
            respond(
                &mut first,
                "200 OK",
                r#"{"tools":[{"id":"execute_checklist","readOnly":false}],"binding":{"mission":"one"}}"#,
            );
            let (mut second, _) = listener.accept().unwrap();
            let (headers, body) = request(&mut second);
            assert!(headers.starts_with("POST /v1/tools/call "));
            assert!(headers
                .to_lowercase()
                .contains("authorization: bearer test-token"));
            assert_eq!(
                body,
                json!({"name":"execute_checklist","arguments":{"intent":"CHK.STARTUP","action":"start"},"binding":{"mission":"one"}})
            );
            respond(&mut second, "200 OK", r#"{"executed":true}"#);
        });
        let client = CoreClient::new("127.0.0.1", port).with_token(Some("test-token".into()));
        let result = call(
            &client,
            "execute_checklist",
            r#"{"intent":"CHK.STARTUP","action":"start"}"#,
        )
        .unwrap();
        assert_eq!(result, json!({"executed":true}));
        server.join().unwrap();
    }

    #[test]
    fn dropped_mutation_response_is_unknown_and_never_retried() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            request(&mut first);
            respond(
                &mut first,
                "200 OK",
                r#"{"tools":[{"id":"execute_checklist","readOnly":false}],"binding":{"mission":"one"}}"#,
            );
            let (mut second, _) = listener.accept().unwrap();
            request(&mut second);
            drop(second);
            listener.set_nonblocking(true).unwrap();
            thread::sleep(std::time::Duration::from_millis(150));
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        });
        let client = CoreClient::new("127.0.0.1", port).with_token(Some("test-token".into()));
        let error = call(&client, "execute_checklist", "{}")
            .unwrap_err()
            .to_string();
        assert!(error.contains("outcome is unknown"), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn core_rejection_reports_status_and_error_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            request(&mut first);
            respond(
                &mut first,
                "200 OK",
                r#"{"tools":[{"id":"execute_checklist","readOnly":false}],"binding":{"mission":"one"}}"#,
            );
            let (mut second, _) = listener.accept().unwrap();
            request(&mut second);
            respond(
                &mut second,
                "409 Conflict",
                r#"{"error":{"code":"TOOL_REJECTED","message":"context changed"}}"#,
            );
        });
        let client = CoreClient::new("127.0.0.1", port).with_token(Some("test-token".into()));
        let error = call(&client, "execute_checklist", "{}")
            .unwrap_err()
            .to_string();
        assert!(error.contains("409"), "{error}");
        assert!(error.contains("TOOL_REJECTED"), "{error}");
        assert!(error.contains("context changed"), "{error}");
        server.join().unwrap();
    }

    #[test]
    fn token_is_required_before_connecting() {
        let client = CoreClient::new("127.0.0.1", 1);
        let error = client
            .tool_request("GET", "/v1/tools", None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("token is unavailable"), "{error}");
    }

    #[test]
    fn invalid_arguments_are_rejected_before_connecting() {
        let client = CoreClient::new("127.0.0.1", 1).with_token(Some("test-token".into()));
        assert!(call(&client, "test", "[]")
            .unwrap_err()
            .to_string()
            .contains("JSON object"));
        assert!(call(&client, "test", "{")
            .unwrap_err()
            .to_string()
            .contains("JSON object"));
    }

    #[test]
    fn mutation_redirect_is_not_followed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut first, _) = listener.accept().unwrap();
            request(&mut first);
            respond(
                &mut first,
                "200 OK",
                r#"{"tools":[{"id":"execute_checklist","readOnly":false}],"binding":{"mission":"one"}}"#,
            );
            let (mut second, _) = listener.accept().unwrap();
            request(&mut second);
            write!(second, "HTTP/1.1 307 Temporary Redirect\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            listener.set_nonblocking(true).unwrap();
            thread::sleep(std::time::Duration::from_millis(150));
            assert_eq!(
                listener.accept().unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        });
        let client = CoreClient::new("127.0.0.1", port).with_token(Some("test-token".into()));
        let error = call(&client, "execute_checklist", "{}")
            .unwrap_err()
            .to_string();
        assert!(error.contains("outcome may be unknown"), "{error}");
        server.join().unwrap();
    }
}
