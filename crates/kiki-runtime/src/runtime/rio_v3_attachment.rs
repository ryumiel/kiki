const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const MAX_FRAME_SAMPLES: usize = 480;

fn encode_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(BASE64[(a >> 2) as usize] as char);
        out.push(BASE64[(((a & 3) << 4) | (b >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            BASE64[(((b & 15) << 2) | (c >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            BASE64[(c & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn encode_pcm(samples: &[i16]) -> String {
    encode_bytes(
        &samples
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect::<Vec<_>>(),
    )
}

fn decode_pcm(encoded: &str) -> Option<Vec<i16>> {
    if encoded.is_empty()
        || !encoded.len().is_multiple_of(4)
        || encoded.len() > 4 * (MAX_FRAME_SAMPLES * 2).div_ceil(3)
    {
        return None;
    }
    let mut bytes = Vec::new();
    for chunk in encoded.as_bytes().as_chunks::<4>().0.iter() {
        let value = |b| BASE64.iter().position(|&x| x == b).map(|v| v as u8);
        let a = value(chunk[0])?;
        let b = value(chunk[1])?;
        bytes.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = value(chunk[2])?;
            bytes.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                bytes.push((c << 6) | value(chunk[3])?);
            }
        } else if chunk[3] != b'=' {
            return None;
        }
    }
    if bytes.is_empty()
        || !bytes.len().is_multiple_of(2)
        || bytes.len() > MAX_FRAME_SAMPLES * 2
        || encode_bytes(&bytes) != encoded
    {
        return None;
    }
    Some(
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decoder_enforces_wire_frame_sample_limit() {
        let frame = vec![123_i16; MAX_FRAME_SAMPLES];
        assert_eq!(decode_pcm(&encode_pcm(&frame)), Some(frame));
        assert_eq!(
            decode_pcm(&encode_pcm(&vec![123_i16; MAX_FRAME_SAMPLES + 1])),
            None
        );
    }
    #[test]
    fn pcm_base64_is_canonical_and_rejects_malformed_frames() {
        assert_eq!(encode_pcm(&[1, -2, 32767]), "AQD+//9/");
        assert_eq!(decode_pcm("AQD+//9/"), Some(vec![1, -2, 32767]));
        for invalid in ["", "AQ=", "AQ==", "AQD_/38=", "AQD+/3/="] {
            assert_eq!(decode_pcm(invalid), None, "{invalid}");
        }
    }
}

use serde_json::{json, Value};

const MAX_UTTERANCE_SAMPLES: usize = 480_000;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Press {
    pub control: String,
    pub context: Value,
    pub edge: u64,
}

struct Capture {
    press: Press,
    operation: String,
    id: u32,
    request: u32,
    samples: Vec<i16>,
    sent: usize,
    down: bool,
    admitted: bool,
    discarded: bool,
}

/// Fixture-only owner. Status, rather than a Start reply, enables capture.
pub(super) struct Attachment {
    generation: u64,
    operation: Option<String>,
    cursor: u32,
    next_request: u32,
    pending: Option<Capture>,
    starting: bool,
    start_request: Option<u32>,
    ending: bool,
    outgoing: Vec<Value>,
    output: Option<Output>,
    interruption: Option<Value>,
    retired: std::collections::HashSet<(String, u32)>,
    end_after_reconnect: bool,
}

impl Attachment {
    pub(super) fn new(generation: u64) -> Self {
        Self {
            generation,
            operation: None,
            cursor: 1,
            next_request: 1,
            pending: None,
            starting: false,
            start_request: None,
            ending: false,
            outgoing: Vec::new(),
            output: None,
            interruption: None,
            retired: std::collections::HashSet::new(),
            end_after_reconnect: false,
        }
    }
    fn request(&mut self) -> u32 {
        let id = self.next_request;
        self.next_request += 1;
        id
    }
    pub(super) fn start(&mut self) {
        self.start_with_prompts(None);
    }
    pub(super) fn start_with_prompts(&mut self, prompts: Option<Value>) -> bool {
        if self.operation.is_some() || self.starting || self.ending {
            return false;
        }
        if let Some(p) = &prompts {
            let Some(fields) = p.as_object() else {
                return false;
            };
            if fields.iter().any(|(k, v)| {
                !matches!(k.as_str(), "user_profile" | "ai_persona")
                    || v.as_str().is_none_or(|s| s.len() > 2048)
            }) {
                return false;
            }
        }
        self.starting = true;
        let id = self.request();
        self.start_request = Some(id);
        let mut message = json!({"type":"start","request_id":id});
        if let Some(prompts) = prompts {
            message["prompts"] = prompts;
        }
        self.outgoing.push(message);
        true
    }
    pub(super) fn status(&mut self, operation: Option<String>, cursor: Option<u32>) {
        if self.ending && operation.is_some() {
            return;
        }
        if self.starting && operation.is_none() && !self.ending {
            return;
        }
        if self.operation != operation {
            self.pending = None;
        }
        self.operation = operation;
        self.cursor = cursor.unwrap_or(1);
        self.starting = false;
        self.start_request = None;
        self.ending = false;
    }
    pub(super) fn press(&mut self, press: Press) -> bool {
        if self.ending || self.operation.is_none() {
            return false;
        }
        if let Some(p) = &mut self.pending {
            if !p.admitted
                && !p.down
                && !p.discarded
                && p.press.control == press.control
                && p.press.context == press.context
                && p.press.context.get("recipient_class").is_none()
            {
                p.press = press;
                p.down = true;
                return true;
            }
            return false;
        }
        let fallback = press.context.get("recipient_class").is_some();
        let waiting = self.output.is_some() && !fallback;
        let discard = self.output.is_some() && fallback;
        let id = self.cursor;
        self.cursor += 1;
        self.pending = Some(Capture {
            press,
            operation: self.operation.clone().unwrap(),
            id,
            request: 0,
            samples: Vec::new(),
            sent: 0,
            down: true,
            admitted: false,
            discarded: discard,
        });
        if !waiting {
            self.send_pending_start();
        }
        true
    }
    fn send_pending_start(&mut self) {
        if self.pending.as_ref().is_none_or(|p| p.request != 0) {
            return;
        }
        let request = self.request();
        let p = self.pending.as_mut().unwrap();
        p.request = request;
        self.outgoing.push(json!({"type":"utterance_start","request_id":request,"operation_id":p.operation,"utterance_id":p.id,"interruption":self.interruption.take().unwrap_or_else(|| json!({"kind":"none"})),"context":p.press.context}));
    }
    pub(super) fn capture(&mut self, press: &Press, samples: &[i16]) {
        let Some(p) = &mut self.pending else {
            return;
        };
        if &p.press != press || !p.down || p.discarded {
            return;
        }
        if p.samples.len().saturating_add(samples.len()) > MAX_UTTERANCE_SAMPLES {
            p.discarded = true;
            p.samples.clear();
            if p.admitted {
                self.abort();
            }
            return;
        }
        p.samples.extend_from_slice(samples);
        if p.admitted {
            self.flush();
        }
    }
    pub(super) fn release(&mut self, press: &Press) {
        let Some(p) = &mut self.pending else {
            return;
        };
        if &p.press != press || !p.down {
            return;
        }
        p.down = false;
        if p.admitted {
            self.finish();
        }
    }
    pub(super) fn reply(&mut self, request: u32, ok: bool) {
        if self.start_request == Some(request) {
            self.start_request = None;
            if !ok {
                self.starting = false;
            }
            return;
        }
        let Some(p) = &mut self.pending else {
            return;
        };
        if p.request != request {
            return;
        }
        if !ok {
            self.pending = None;
            return;
        }
        p.admitted = true;
        if p.discarded {
            self.abort();
            return;
        }
        self.flush();
        if self.pending.as_ref().is_some_and(|p| !p.down) {
            self.finish();
        }
    }
    fn flush(&mut self) {
        let p = self.pending.as_mut().unwrap();
        for chunk in p.samples[p.sent..].chunks(MAX_FRAME_SAMPLES) {
            self.outgoing.push(json!({"type":"input_audio","operation_id":p.operation,"utterance_id":p.id,"start_sample":p.sent,"pcm_base64":encode_pcm(chunk)}));
            p.sent += chunk.len();
        }
    }
    fn finish(&mut self) {
        let p = self.pending.take().unwrap();
        let request = self.request();
        self.outgoing.push(json!({"type":"utterance_end","request_id":request,"operation_id":p.operation,"utterance_id":p.id,"final_samples":p.sent}));
    }
    fn abort(&mut self) {
        let p = self.pending.take().unwrap();
        let request = self.request();
        self.outgoing.push(json!({"type":"input_abort","request_id":request,"operation_id":p.operation,"utterance_id":p.id}));
    }
    pub(super) fn end(&mut self, sink: &dyn super::AudioPlaybackSink) {
        if self.ending {
            return;
        }
        self.ending = true;
        if let Some(o) = &mut self.output {
            o.report_interruption = false;
        }
        self.retire_output(sink);
        let unsent_start = self.outgoing.iter().any(|m| m["type"] == "utterance_start");
        self.outgoing.retain(|m| {
            !matches!(
                m["type"].as_str(),
                Some("utterance_start" | "input_audio" | "utterance_end")
            )
        });
        if unsent_start {
            self.pending = None;
        }
        if let Some(p) = &mut self.pending {
            p.discarded = true;
            p.samples.clear();
        }
        let request = self.request();
        self.outgoing
            .push(json!({"type":"end","request_id":request,"operation_id":self.operation}));
        self.operation = None;
    }
    pub(super) fn detach(&mut self, sink: &dyn super::AudioPlaybackSink) {
        self.ending = true;
        if let Some(o) = &mut self.output {
            o.report_interruption = false;
        }
        self.retire_output(sink);
        self.pending = None;
        self.operation = None;
        self.outgoing.clear();
        self.interruption = None;
        self.generation += 1;
        self.starting = false;
    }
    pub(super) fn recover(&mut self, operation: Option<String>, cursor: Option<u32>) {
        self.pending = None;
        self.outgoing.clear();
        self.operation = operation;
        self.cursor = cursor.unwrap_or(1);
        self.starting = false;
        self.start_request = None;
        self.ending = false;
    }
    pub(super) fn take_outgoing(&mut self) -> Vec<Value> {
        std::mem::take(&mut self.outgoing)
    }
}

#[cfg(test)]
mod admission_tests {
    use super::*;
    fn press(control: &str) -> Press {
        Press {
            control: control.into(),
            edge: 1,
            context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
        }
    }
    fn open() -> Attachment {
        let mut a = Attachment::new(1);
        a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
        a
    }
    #[test]
    fn matching_repress_flushes_once_after_grant_and_excludes_other_controls() {
        let mut a = open();
        let first = press("first");
        assert!(a.press(first.clone()));
        let start = a.take_outgoing();
        let request = start[0]["request_id"].as_u64().unwrap() as u32;
        a.capture(&first, &[1, 2]);
        a.release(&first);
        assert!(!a.press(press("other")));
        let mut repress = first.clone();
        repress.edge = 2;
        assert!(a.press(repress.clone()));
        a.capture(&first, &[99]);
        a.capture(&repress, &[3]);
        assert!(a.take_outgoing().is_empty());
        a.reply(request, true);
        let media = a.take_outgoing();
        assert_eq!(media.len(), 1);
        assert_eq!(media[0]["start_sample"], 0);
        assert_eq!(
            decode_pcm(media[0]["pcm_base64"].as_str().unwrap()),
            Some(vec![1, 2, 3])
        );
        a.release(&first);
        assert!(a.take_outgoing().is_empty());
        a.release(&repress);
        let end = a.take_outgoing();
        assert_eq!(end[0]["final_samples"], 3);
    }
    #[test]
    fn overflowing_pending_capture_aborts_late_grant() {
        let mut a = open();
        let p = press("one");
        assert!(a.press(p.clone()));
        let request = a.take_outgoing()[0]["request_id"].as_u64().unwrap() as u32;
        a.capture(&p, &vec![0; MAX_UTTERANCE_SAMPLES + 1]);
        a.release(&p);
        assert!(a.take_outgoing().is_empty());
        a.reply(request, true);
        let wire = a.take_outgoing();
        assert_eq!(wire.len(), 1);
        assert_eq!(wire[0]["type"], "input_abort");
    }
}

pub(super) struct Framed {
    reader: tokio::io::BufReader<tokio::net::tcp::OwnedReadHalf>,
    writer: tokio::net::tcp::OwnedWriteHalf,
    incoming: Vec<u8>,
}
impl Framed {
    pub(super) async fn connect(addr: std::net::SocketAddr) -> std::io::Result<Self> {
        let stream = tokio::net::TcpStream::connect(addr).await?;
        Ok(Self::from_stream(stream))
    }
    fn from_stream(stream: tokio::net::TcpStream) -> Self {
        let (reader, writer) = stream.into_split();
        Self {
            reader: tokio::io::BufReader::new(reader),
            writer,
            incoming: Vec::new(),
        }
    }
    pub(super) async fn send(&mut self, value: &Value) -> std::io::Result<()> {
        use tokio::io::AsyncWriteExt;
        let mut bytes = serde_json::to_vec(value).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        if bytes.len() > 65_536 {
            return Err(std::io::Error::other("line too large"));
        }
        self.writer.write_all(&bytes).await
    }
    pub(super) async fn read(&mut self) -> std::io::Result<Value> {
        use tokio::io::AsyncBufReadExt;
        loop {
            let available = self.reader.fill_buf().await?;
            if available.is_empty() {
                return Err(std::io::Error::other("truncated frame"));
            }
            let end = available.iter().position(|b| *b == b'\n');
            let count = end.map_or(available.len(), |i| i + 1);
            if self.incoming.len() + count > 65_536 {
                return Err(std::io::Error::other("line too large"));
            }
            self.incoming.extend_from_slice(&available[..count]);
            self.reader.consume(count);
            if end.is_some() {
                break;
            }
        }
        let line = std::mem::take(&mut self.incoming);
        serde_json::from_slice(&line).map_err(std::io::Error::other)
    }
    pub(super) async fn flush(&mut self, attachment: &mut Attachment) -> std::io::Result<()> {
        for message in attachment.take_outgoing() {
            self.send(&message).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;
    use std::io::BufRead;
    use std::process::{Command, Stdio};
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    #[tokio::test]
    async fn lost_start_and_end_replies_settle_from_reconnect_status() {
        use tokio::io::AsyncBufReadExt;
        let executable = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug/kiki-rio-820-fixture.exe");
        if !executable.exists() {
            eprintln!("SKIP: deterministic Go fixture executable absent");
            return;
        }
        let mut child = Child(
            Command::new(executable)
                .args(["-provider", "deterministic", "-listen", "127.0.0.1:0"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut line = String::new();
        std::io::BufReader::new(child.0.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let addr = line
            .trim()
            .strip_prefix("Kiki Rio v3 listening on ")
            .unwrap()
            .parse()
            .unwrap();
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":1,"version":3}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["type"], "hello_reply");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        peer.send(&json!({"type":"media_ready","request_id":2,"ready":true}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["result"], "ok");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        a.next_request = 3;
        a.start();
        peer.flush(&mut a).await.unwrap();
        assert!(!peer.reader.fill_buf().await.unwrap().is_empty());
        a.detach(&sink);
        drop(peer); // Start reply was never decoded or delivered to Attachment.
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":3,"version":3}))
            .await
            .unwrap();
        let status = loop {
            let frame = peer.read().await.unwrap();
            if frame["type"] == "status" {
                break frame;
            }
        };
        let operation = status["operation_id"].as_str().unwrap().to_string();
        a.recover(
            Some(operation),
            status["next_utterance_id"].as_u64().map(|n| n as u32),
        );
        assert!(a.take_outgoing().is_empty());
        a.end(&sink);
        peer.flush(&mut a).await.unwrap();
        assert!(!peer.reader.fill_buf().await.unwrap().is_empty());
        a.detach(&sink);
        drop(peer); // End reply was never decoded or delivered to Attachment.
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":4,"version":3}))
            .await
            .unwrap();
        let status = loop {
            let frame = peer.read().await.unwrap();
            if frame["type"] == "status" {
                break frame;
            }
        };
        assert!(status["operation_id"].is_null());
        a.recover(None, None);
        assert!(a.take_outgoing().is_empty());
        assert!(!a.press(Press {
            control: "tx".into(),
            edge: 1,
            context: json!({"recipient_class":"Tower"})
        }));
    }
    #[tokio::test]
    async fn scripted_late_grant_after_end_only_releases_lease_once() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Framed::from_stream(stream);
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        let p = Press {
            control: "tx".into(),
            edge: 1,
            context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
        };
        assert!(a.press(p.clone()));
        a.capture(&p, &[1, 2]);
        a.release(&p);
        client.flush(&mut a).await.unwrap();
        let start = server.read().await.unwrap();
        a.end(&sink);
        client.flush(&mut a).await.unwrap();
        assert_eq!(server.read().await.unwrap()["type"], "end");
        let grant = json!({"type":"reply","request_id":start["request_id"],"result":"ok"});
        server.send(&grant).await.unwrap();
        let reply = client.read().await.unwrap();
        a.receive(&sink, 1, &reply).unwrap();
        client.flush(&mut a).await.unwrap();
        let abort = server.read().await.unwrap();
        assert_eq!(abort["type"], "input_abort");
        assert_eq!(abort["operation_id"], op);
        server.send(&grant).await.unwrap();
        let duplicate = client.read().await.unwrap();
        a.receive(&sink, 1, &duplicate).unwrap();
        assert!(a.take_outgoing().is_empty());
    }
    #[tokio::test]
    async fn scripted_peer_waits_for_retirement_and_delayed_grant() {
        use crate::runtime::{AudioAbortReason, AudioTerminal, AudioTerminalSnapshot};
        use std::time::Duration;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Framed::from_stream(stream);
        let sink = super::output_tests::Sink::default();
        let op = "0123456789abcdef0123456789abcdef";
        let mut a = Attachment::new(1);
        a.status(Some(op.into()), Some(1));
        assert!(a.output_audio(&sink, 1, op, 3, 0, &[7]));
        let p = Press {
            control: "tx".into(),
            edge: 1,
            context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
        };
        assert!(a.press(p.clone()));
        a.capture(&p, &[11, 12]);
        a.release(&p);
        assert!(!a.retire_output(&sink));
        client.flush(&mut a).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(25), server.read())
                .await
                .is_err()
        );
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Aborted(AudioAbortReason::Interrupted),
            checkpoint: None,
        });
        assert!(a.retire_output(&sink));
        client.flush(&mut a).await.unwrap();
        let start = server.read().await.unwrap();
        assert_eq!(
            start["interruption"],
            json!({"kind":"position_unavailable","output_id":3})
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(25), server.read())
                .await
                .is_err()
        );
        server
            .send(&json!({"type":"reply","request_id":start["request_id"],"result":"ok"}))
            .await
            .unwrap();
        let grant = client.read().await.unwrap();
        a.reply(grant["request_id"].as_u64().unwrap() as u32, true);
        client.flush(&mut a).await.unwrap();
        let audio = server.read().await.unwrap();
        assert_eq!(audio["start_sample"], 0);
        assert_eq!(
            decode_pcm(audio["pcm_base64"].as_str().unwrap()),
            Some(vec![11, 12])
        );
        assert_eq!(server.read().await.unwrap()["final_samples"], 2);
    }
    #[tokio::test]
    async fn deterministic_go_peer_accepts_buffered_input() {
        let executable = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug/kiki-rio-820-fixture.exe");
        if !executable.exists() {
            eprintln!("SKIP: deterministic Go fixture executable absent");
            return;
        }
        let mut child = Child(
            Command::new(executable)
                .args(["-provider", "deterministic", "-listen", "127.0.0.1:0"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut line = String::new();
        std::io::BufReader::new(child.0.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let addr = line
            .trim()
            .strip_prefix("Kiki Rio v3 listening on ")
            .unwrap()
            .parse()
            .unwrap();
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":1,"version":3}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["type"], "hello_reply");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        peer.send(&json!({"type":"media_ready","request_id":2,"ready":true}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["result"], "ok");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        let mut a = Attachment::new(1);
        a.next_request = 3;
        a.start();
        peer.flush(&mut a).await.unwrap();
        assert_eq!(peer.read().await.unwrap()["result"], "ok");
        let status = peer.read().await.unwrap();
        let sink = super::output_tests::Sink::default();
        a.receive(&sink, 1, &status).unwrap();
        let p = Press {
            control: "tx".into(),
            edge: 1,
            context: json!({"recipient_class":"Tower"}),
        };
        assert!(a.press(p.clone()));
        a.capture(&p, &[1, 2, 3]);
        a.release(&p);
        peer.flush(&mut a).await.unwrap();
        let reply = peer.read().await.unwrap();
        assert_eq!(reply["result"], "ok");
        a.receive(&sink, 1, &reply).unwrap();
        peer.flush(&mut a).await.unwrap();
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        assert_eq!(peer.read().await.unwrap()["result"], "ok");
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        let output = peer.read().await.unwrap();
        assert_eq!(output["type"], "output_audio");
        a.receive(&sink, 1, &output).unwrap();
        let done = loop {
            let frame = peer.read().await.unwrap();
            if frame["type"] == "output_done" {
                break frame;
            }
            assert_eq!(frame["type"], "output_audio");
            a.receive(&sink, 1, &frame).unwrap();
        };
        a.receive(&sink, 1, &done).unwrap();
        let fallback = Press {
            control: "fallback".into(),
            edge: 1,
            context: json!({"recipient_class":"Tower"}),
        };
        assert!(a.press(fallback.clone()));
        a.capture(&fallback, &[55]);
        a.release(&fallback);
        peer.flush(&mut a).await.unwrap();
        let busy = peer.read().await.unwrap();
        assert_eq!(busy["result"], "busy");
        a.receive(&sink, 1, &busy).unwrap();
        assert!(a.take_outgoing().is_empty());
        *sink.terminal.lock().unwrap() = Some(crate::runtime::AudioTerminalSnapshot {
            outcome: crate::runtime::AudioTerminal::Drained,
            checkpoint: done["final_samples"].as_u64(),
        });
        assert!(a.observe_drain(&sink));
        peer.flush(&mut a).await.unwrap();
        assert_eq!(peer.read().await.unwrap()["type"], "status");
        assert!(a.take_outgoing().is_empty());
        a.detach(&sink);
        drop(peer);
        let mut peer = Framed::connect(addr).await.unwrap();
        peer.send(&json!({"type":"hello","request_id":1,"version":3}))
            .await
            .unwrap();
        assert_eq!(peer.read().await.unwrap()["type"], "hello_reply");
        let resumed = peer.read().await.unwrap();
        a.recover(
            resumed["operation_id"].as_str().map(str::to_string),
            resumed["next_utterance_id"].as_u64().map(|n| n as u32),
        );
        assert!(a.operation.is_some());
        assert!(a.take_outgoing().is_empty());
        a.end(&sink);
        peer.flush(&mut a).await.unwrap();
        let ended = peer.read().await.unwrap();
        assert_eq!(ended["result"], "ok");
        let idle = peer.read().await.unwrap();
        assert!(idle["operation_id"].is_null());
        a.receive(&sink, a.generation, &idle).unwrap();
        assert!(!a.press(Press {
            control: "tx".into(),
            edge: 1,
            context: json!({"recipient_class":"Tower"})
        }));
    }
}

struct Output {
    generation: u64,
    operation: String,
    id: u32,
    owner: u64,
    next_sample: usize,
    done: bool,
    retiring: bool,
    report_interruption: bool,
}
impl Attachment {
    pub(super) fn output_audio(
        &mut self,
        sink: &dyn super::AudioPlaybackSink,
        generation: u64,
        operation: &str,
        id: u32,
        start: usize,
        samples: &[i16],
    ) -> bool {
        if generation != self.generation
            || self.operation.as_deref() != Some(operation)
            || samples.is_empty()
            || samples.len() > MAX_FRAME_SAMPLES
            || self.retired.contains(&(operation.to_string(), id))
        {
            return false;
        }
        if self.output.is_none() {
            if start != 0 {
                return false;
            }
            let Ok(owner) = sink.begin() else {
                return false;
            };
            self.output = Some(Output {
                generation,
                operation: operation.into(),
                id,
                owner,
                next_sample: 0,
                done: false,
                retiring: false,
                report_interruption: true,
            });
        }
        let o = self.output.as_mut().unwrap();
        if o.generation != generation
            || o.operation != operation
            || o.id != id
            || o.retiring
            || o.done
            || o.next_sample != start
        {
            return false;
        }
        let bytes: Vec<_> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        if sink.write_samples(o.owner, &bytes).is_err() {
            sink.abort(o.owner, super::AudioAbortReason::DeviceReset);
            o.retiring = true;
            return false;
        }
        o.next_sample += samples.len();
        true
    }
    pub(super) fn output_done(
        &mut self,
        sink: &dyn super::AudioPlaybackSink,
        generation: u64,
        operation: &str,
        id: u32,
        total: usize,
    ) -> bool {
        let Some(o) = self.output.as_mut() else {
            return false;
        };
        if o.generation != generation
            || o.operation != operation
            || o.id != id
            || o.next_sample != total
            || o.done
            || o.retiring
        {
            return false;
        }
        if sink.finish(o.owner).is_err() {
            return false;
        }
        o.done = true;
        true
    }
    pub(super) fn retire_output(&mut self, sink: &dyn super::AudioPlaybackSink) -> bool {
        let Some(o) = self.output.as_mut() else {
            return true;
        };
        if !o.retiring {
            sink.abort(o.owner, super::AudioAbortReason::Interrupted);
            o.retiring = true;
        }
        let Some(terminal) = sink.terminal_snapshot(o.owner) else {
            return false;
        };
        if terminal.outcome == super::AudioTerminal::Drained && o.done {
            o.retiring = false;
            return self.observe_drain(sink);
        }
        if !matches!(terminal.outcome, super::AudioTerminal::Aborted(_)) {
            return false;
        }
        let output = self.output.take().unwrap();
        sink.release(output.owner);
        self.retired.insert((output.operation.clone(), output.id));
        self.interruption = if self.ending || !output.report_interruption {
            None
        } else {
            Some(match terminal.checkpoint {
                Some(n) if n <= output.next_sample as u64 => {
                    json!({"kind":"position_estimated","output_id":output.id,"played_samples":n})
                }
                _ => json!({"kind":"position_unavailable","output_id":output.id}),
            })
        };
        if !self.ending {
            if self
                .pending
                .as_ref()
                .is_some_and(|p| p.request == 0 && p.discarded)
            {
                self.pending = None;
            } else {
                self.send_pending_start();
            }
        }
        true
    }
    pub(super) fn observe_drain(&mut self, sink: &dyn super::AudioPlaybackSink) -> bool {
        let Some(o) = self.output.as_ref() else {
            return false;
        };
        if !o.done || o.retiring {
            return false;
        }
        let Some(snapshot) = sink.terminal_snapshot(o.owner) else {
            return false;
        };
        if snapshot.outcome != super::AudioTerminal::Drained {
            return false;
        }
        let Some(checkpoint) = snapshot.checkpoint else {
            return false;
        };
        if checkpoint != o.next_sample as u64 {
            return false;
        }
        let o = self.output.take().unwrap();
        sink.release(o.owner);
        self.retired.insert((o.operation.clone(), o.id));
        if o.generation == self.generation && !self.ending {
            self.outgoing.push(json!({"type":"playback","operation_id":o.operation,"output_id":o.id,"played_samples":checkpoint,"state":"complete"}));
        }
        if !self.ending {
            self.send_pending_start();
        }
        true
    }
}

#[cfg(test)]
mod output_tests {
    use super::*;
    use crate::runtime::{
        AudioAbortReason, AudioPlaybackSink, AudioTerminal, AudioTerminalSnapshot,
    };
    use std::sync::Mutex;
    #[derive(Default)]
    pub(super) struct Sink {
        pub(super) terminal: Mutex<Option<AudioTerminalSnapshot>>,
        bytes: Mutex<Vec<u8>>,
    }
    impl AudioPlaybackSink for Sink {
        fn begin(&self) -> Result<u64, crate::error::PlaybackError> {
            Ok(7)
        }
        fn write_samples(&self, _: u64, bytes: &[u8]) -> Result<(), Box<dyn std::error::Error>> {
            self.bytes.lock().unwrap().extend_from_slice(bytes);
            Ok(())
        }
        fn finish(&self, _: u64) -> Result<(), crate::error::PlaybackError> {
            Ok(())
        }
        fn abort(&self, _: u64, _: AudioAbortReason) {}
        fn terminal(&self, _: u64) -> Option<AudioTerminal> {
            self.terminal.lock().unwrap().map(|s| s.outcome)
        }
        fn terminal_snapshot(&self, _: u64) -> Option<AudioTerminalSnapshot> {
            *self.terminal.lock().unwrap()
        }
        fn release(&self, _: u64) {}
        fn progress(&self) -> u64 {
            0
        }
        fn pending(&self) -> u64 {
            0
        }
        fn has_output(&self, _: u64) -> bool {
            true
        }
    }
    #[test]
    fn retirement_fences_stale_output_before_interruption() {
        let mut a = Attachment::new(42);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        let sink = Sink::default();
        assert!(a.output_audio(&sink, 42, op, 4, 0, &[1, 2]));
        assert!(!a.output_audio(&sink, 41, op, 4, 2, &[3]));
        let direct = Press {
            control: "tx".into(),
            edge: 1,
            context: json!({"ptt_channel":{"channel":"TX4","radio_name":null,"frequency_mhz":null,"recipient":null,"recipient_type":"SystemAgent","recipient_category":null}}),
        };
        assert!(a.press(direct.clone()));
        a.capture(&direct, &[5]);
        assert!(a.take_outgoing().is_empty());
        assert!(!a.retire_output(&sink));
        assert!(!a.output_audio(&sink, 42, op, 4, 2, &[3]));
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Aborted(AudioAbortReason::Interrupted),
            checkpoint: Some(1),
        });
        assert!(a.retire_output(&sink));
        assert!(!a.output_audio(&sink, 42, op, 4, 0, &[9]));
        assert_eq!(
            a.take_outgoing()[0]["interruption"],
            json!({"kind":"position_estimated","output_id":4,"played_samples":1})
        );
    }
    #[test]
    fn end_fences_queued_media_and_reconnect_never_replays() {
        let mut a = Attachment::new(1);
        let sink = Sink::default();
        a.start();
        a.end(&sink);
        let frames = a.take_outgoing();
        assert_eq!(frames.len(), 2);
        assert!(frames[1]["operation_id"].is_null());
        a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
        assert!(a.operation.is_none());
        a.status(None, None);
        assert!(a.operation.is_none());
        a.recover(Some("0123456789abcdef0123456789abcdef".into()), Some(9));
        let p = Press {
            control: "tx".into(),
            edge: 1,
            context: json!({"recipient_class":"Tower"}),
        };
        assert!(a.press(p.clone()));
        a.capture(&p, &[1]);
        a.detach(&sink);
        assert!(a.take_outgoing().is_empty());
        a.recover(Some("0123456789abcdef0123456789abcdef".into()), Some(10));
        assert!(a.take_outgoing().is_empty());
        assert!(a.press(p));
        assert_eq!(a.take_outgoing()[0]["utterance_id"], 10);
    }
    #[test]
    fn output_done_is_not_device_drain() {
        let mut a = Attachment::new(1);
        let op = "0123456789abcdef0123456789abcdef";
        a.status(Some(op.into()), Some(1));
        let sink = Sink::default();
        assert!(a.output_audio(&sink, 1, op, 1, 0, &[8]));
        assert!(a.output_done(&sink, 1, op, 1, 1));
        assert!(!a.observe_drain(&sink));
        *sink.terminal.lock().unwrap() = Some(AudioTerminalSnapshot {
            outcome: AudioTerminal::Drained,
            checkpoint: Some(1),
        });
        assert!(a.observe_drain(&sink));
        assert_eq!(a.take_outgoing()[0]["state"], "complete");
    }
}
impl Attachment {
    pub(super) fn receive(
        &mut self,
        sink: &dyn super::AudioPlaybackSink,
        generation: u64,
        message: &Value,
    ) -> Result<(), &'static str> {
        if generation != self.generation {
            return Ok(());
        }
        let kind = message["type"].as_str().ok_or("missing type")?;
        let number = |key: &str| {
            message[key]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or("invalid number")
        };
        match kind {
            "reply" => self.reply(
                number("request_id")?,
                message["result"].as_str().ok_or("missing result")? == "ok",
            ),
            "status" => {
                let operation = if message["operation_id"].is_null() {
                    None
                } else {
                    Some(
                        message["operation_id"]
                            .as_str()
                            .ok_or("invalid operation")?
                            .to_string(),
                    )
                };
                let cursor = if operation.is_some() {
                    Some(number("next_utterance_id")?)
                } else {
                    None
                };
                self.status(operation, cursor);
            }
            "output_audio" => {
                let operation = message["operation_id"]
                    .as_str()
                    .ok_or("invalid operation")?;
                let id = number("output_id")?;
                let start = number("start_sample")? as usize;
                let samples = decode_pcm(message["pcm_base64"].as_str().ok_or("invalid audio")?)
                    .ok_or("invalid audio")?;
                self.output_audio(sink, generation, operation, id, start, &samples);
            }
            "output_done" => {
                let operation = message["operation_id"]
                    .as_str()
                    .ok_or("invalid operation")?;
                self.output_done(
                    sink,
                    generation,
                    operation,
                    number("output_id")?,
                    number("final_samples")? as usize,
                );
            }
            "output_abort" => {
                let operation = message["operation_id"]
                    .as_str()
                    .ok_or("invalid operation")?;
                let id = number("output_id")?;
                if let Some(o) = &mut self.output {
                    if o.operation == operation && o.id == id && !o.retiring {
                        o.report_interruption = false;
                        o.retiring = true;
                        sink.abort(o.owner, super::AudioAbortReason::Incomplete);
                    }
                }
            }
            "hello_reply" | "transcript" | "input_aborted" => {}
            _ => return Err("unknown message"),
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WriteOutcome {
    Sent,
    EndQueued,
    ReconnectForEnd,
    Empty,
}

/// A single owner advances one frame at a time and gives End priority at every write boundary.
pub(super) async fn owner_write_next<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    attachment: &mut Attachment,
    sink: &dyn super::AudioPlaybackSink,
    end_rx: &mut tokio::sync::mpsc::Receiver<()>,
) -> std::io::Result<WriteOutcome> {
    use tokio::io::AsyncWriteExt;
    if attachment.outgoing.is_empty() {
        if end_rx.try_recv().is_ok() {
            attachment.end(sink);
            return Ok(WriteOutcome::EndQueued);
        }
        return Ok(WriteOutcome::Empty);
    }
    let message = attachment.outgoing.remove(0);
    let mut bytes = serde_json::to_vec(&message).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    if bytes.len() > 65_536 {
        return Err(std::io::Error::other("line too large"));
    }
    let mut written = 0;
    let mut control_open = true;
    while written < bytes.len() {
        tokio::select! {
            biased;
            command = end_rx.recv(), if control_open => {
                if command.is_none() { control_open = false; continue; }
                if attachment.ending { continue; }
                if written == 0 {
                    attachment.end(sink);
                    return Ok(WriteOutcome::EndQueued);
                }
                writer.shutdown().await?;
                attachment.detach(sink);
                attachment.end_after_reconnect = true;
                return Ok(WriteOutcome::ReconnectForEnd);
            }
            result = writer.write(&bytes[written..]) => {
                let count = result?;
                if count == 0 { return Err(std::io::Error::new(std::io::ErrorKind::WriteZero, "voice frame")); }
                written += count;
            }
        }
    }
    Ok(WriteOutcome::Sent)
}

impl Framed {
    /// Settle reconnect only from the first authoritative status; never replay old frames.
    pub(super) async fn settle_reconnect(
        &mut self,
        attachment: &mut Attachment,
        sink: &dyn super::AudioPlaybackSink,
    ) -> std::io::Result<()> {
        loop {
            let message = self.read().await?;
            if message["type"] != "status" {
                continue;
            }
            let operation = if message["operation_id"].is_null() {
                None
            } else {
                Some(
                    message["operation_id"]
                        .as_str()
                        .ok_or_else(|| std::io::Error::other("invalid operation"))?
                        .to_string(),
                )
            };
            let cursor = if operation.is_some() {
                Some(
                    message["next_utterance_id"]
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| std::io::Error::other("invalid cursor"))?,
                )
            } else {
                None
            };
            attachment.recover(operation, cursor);
            if std::mem::take(&mut attachment.end_after_reconnect) {
                attachment.end(sink);
            }
            return Ok(());
        }
    }
}
#[cfg(test)]
mod owner_tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    #[tokio::test]
    async fn end_interrupts_partial_frame_and_is_settled_after_reconnect() {
        let (mut writer, mut reader) = tokio::io::duplex(1);
        let (end_tx, mut end_rx) = tokio::sync::mpsc::channel(1);
        let task = tokio::spawn(async move {
            let sink = super::output_tests::Sink::default();
            let mut a = Attachment::new(1);
            a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
            assert!(a.press(Press {
                control: "tx".into(),
                edge: 1,
                context: json!({"recipient_class":"Tower"})
            }));
            let outcome = owner_write_next(&mut writer, &mut a, &sink, &mut end_rx)
                .await
                .unwrap();
            (outcome, a)
        });
        let mut first = [0_u8; 1];
        reader.read_exact(&mut first).await.unwrap();
        end_tx.send(()).await.unwrap();
        let (outcome, mut a) = task.await.unwrap();
        assert_eq!(outcome, WriteOutcome::ReconnectForEnd);
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).await.unwrap();
        assert!(a.end_after_reconnect);
        assert!(a.take_outgoing().is_empty());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Framed::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        let mut server = Framed::from_stream(stream);
        server
            .send(&json!({"type":"reply","request_id":77,"result":"ok"}))
            .await
            .unwrap();
        server.send(&json!({"type":"status","operation_id":"0123456789abcdef0123456789abcdef","next_utterance_id":2})).await.unwrap();
        let sink = super::output_tests::Sink::default();
        client.settle_reconnect(&mut a, &sink).await.unwrap();
        let frames = a.take_outgoing();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["type"], "end");
        assert_eq!(
            frames[0]["operation_id"],
            "0123456789abcdef0123456789abcdef"
        );
    }
    #[tokio::test]
    async fn end_before_write_fences_media_without_closing_stream() {
        let (mut writer, mut reader) = tokio::io::duplex(16);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let sink = super::output_tests::Sink::default();
        let mut a = Attachment::new(1);
        a.status(Some("0123456789abcdef0123456789abcdef".into()), Some(1));
        assert!(a.press(Press {
            control: "tx".into(),
            edge: 1,
            context: json!({"recipient_class":"Tower"})
        }));
        tx.send(()).await.unwrap();
        assert_eq!(
            owner_write_next(&mut writer, &mut a, &sink, &mut rx)
                .await
                .unwrap(),
            WriteOutcome::EndQueued
        );
        assert_eq!(a.take_outgoing()[0]["type"], "end");
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(10), reader.read_u8())
                .await
                .is_err()
        );
    }
    #[test]
    fn prompts_are_snapshotted_only_for_first_start() {
        let mut a = Attachment::new(1);
        let mut prompts = json!({"user_profile":"pilot"});
        assert!(a.start_with_prompts(Some(prompts.clone())));
        prompts["user_profile"] = json!("changed");
        assert!(!a.start_with_prompts(Some(prompts)));
        let frames = a.take_outgoing();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["prompts"]["user_profile"], "pilot");
    }
}
