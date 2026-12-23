use super::*;
use ring::pbkdf2;
use rustls::HandshakeKind;
use serde::de::DeserializeOwned;
use std::num::NonZeroU32;

const ENROLL_ALPN: &[u8] = b"kiki-rio-enroll/1";
const ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
const PROVER: &[u8] = b"enrolling-client";
const VERIFIER: &[u8] = b"rio-host";
const PBKDF_ITERATIONS: NonZeroU32 = NonZeroU32::new(100_000).unwrap();

pub(crate) fn normalize_code(code: &str) -> Result<Zeroizing<[u8; 8]>, PairingError> {
    let input = code.as_bytes();
    let mut normalized = Zeroizing::new([0; 8]);
    match input {
        [_, _, _, _, b'-', _, _, _, _] => {
            normalized[..4].copy_from_slice(&input[..4]);
            normalized[4..].copy_from_slice(&input[5..]);
        }
        input if input.len() == 8 => normalized.copy_from_slice(input),
        _ if legacy_code(code) => return Err(PairingError::RioUpdateRequired),
        _ => return Err(PairingError::CodeRejected),
    }
    normalized.make_ascii_uppercase();
    if !normalized.iter().all(|symbol| ALPHABET.contains(symbol)) {
        return Err(PairingError::CodeRejected);
    }
    Ok(normalized)
}

fn legacy_code(code: &str) -> bool {
    let Some(encoded) = code
        .strip_prefix("kiki1.")
        .filter(|value| value.len() == 75)
    else {
        return false;
    };
    URL_SAFE_NO_PAD
        .decode(encoded)
        .map(Zeroizing::new)
        .is_ok_and(|decoded| decoded.len() == 56 && decoded[..8] != [0; 8])
}

#[cfg(any(target_os = "ios", test))]
pub(crate) fn valid_scan_code(code: &str) -> bool {
    let bytes = code.as_bytes();
    normalize_code(code).is_ok_and(|normalized| {
        matches!(bytes, [_, _, _, _, b'-', _, _, _, _])
            && bytes[..4] == normalized[..4]
            && bytes[5..] == normalized[4..]
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    #[serde(rename = "type")]
    kind: String,
    invitation: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Challenge {
    #[serde(rename = "type")]
    kind: String,
    share: String,
    confirmation: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StatusReply {
    #[serde(rename = "type")]
    kind: String,
    status: String,
}

#[derive(Serialize)]
struct Registration<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    installation: &'a str,
    credential: &'a str,
    deviceid: String,
    device: &'a str,
    app: &'static str,
}

pub(super) fn enroll(
    saved: &mut SavedPairings,
    address: SocketAddr,
    input: &str,
    device: &str,
    app: &'static str,
    load_device_id: impl Fn() -> Result<[u8; 16], PairingError>,
    mut persist: impl FnMut(&SavedPairings) -> Result<(), PairingError>,
) -> Result<(), PairingError> {
    let code = normalize_code(input)?;
    let (mut stream, pin) = prove_host(address, &code)?;
    if saved.resume_pairing(address, pin, &load_device_id, &mut persist)? {
        return Ok(());
    }
    let device_id = load_device_id()?;
    saved.staged = Some(InstallationPairing {
        pin,
        address: address.to_string(),
        installation: random()?,
        credential: random()?,
    });
    persist(saved)?;
    let staged = saved.staged.as_ref().ok_or(PairingError::Storage)?;
    let installation = Zeroizing::new(URL_SAFE_NO_PAD.encode(staged.installation));
    let credential = Zeroizing::new(URL_SAFE_NO_PAD.encode(staged.credential));
    let result = send(
        &mut stream,
        &Registration {
            kind: "enroll",
            installation: &installation,
            credential: &credential,
            deviceid: URL_SAFE_NO_PAD.encode(device_id),
            device,
            app,
        },
    )
    .and_then(|()| require_success(&mut stream, "enroll"));
    saved.finish_pairing(result, persist)
}

fn prove_host(address: SocketAddr, code: &[u8; 8]) -> Result<(PairStream, [u8; 32]), PairingError> {
    let mut stream = connect_tls(address, None, &[ENROLL_ALPN])?;
    let tls = &stream.get_ref().conn;
    if tls.handshake_kind() == Some(HandshakeKind::Resumed) {
        return Err(PairingError::Unavailable);
    }
    let certificate = tls
        .peer_certificates()
        .and_then(|chain| chain.first())
        .ok_or(PairingError::Unavailable)?;
    let certificate =
        ParsedCertificate::try_from(certificate).map_err(|_| PairingError::Unavailable)?;
    let pin = <[u8; 32]>::from(Sha256::digest(
        certificate.subject_public_key_info().as_ref(),
    ));
    let exporter = Zeroizing::new(
        tls.export_keying_material([0; 32], b"EXPORTER-Channel-Binding", None)
            .map_err(|_| PairingError::Unavailable)?,
    );
    let invitation: Invite = receive(&mut stream).map_err(|_| PairingError::CodeRejected)?;
    if invitation.kind != "invitation" {
        return Err(PairingError::CodeRejected);
    }
    let id = decode::<16>(&invitation.invitation)?;
    let mut binding = Zeroizing::new(Vec::new());
    for field in [
        b"kiki-rio first enrollment v1".as_slice(),
        ENROLL_ALPN,
        b"SPAKE2+-P256-SHA256-HKDF-HMAC",
        PROVER,
        VERIFIER,
        &id,
        exporter.as_slice(),
        &pin,
    ] {
        binding.extend_from_slice(&(field.len() as u16).to_be_bytes());
        binding.extend_from_slice(field);
    }
    complete_proof(&mut stream, &binding, &id, code)?;
    Ok((stream, pin))
}

fn complete_proof(
    stream: &mut PairStream,
    binding: &[u8],
    id: &[u8; 16],
    code: &[u8; 8],
) -> Result<(), PairingError> {
    let input = spake2p::pbkdf_input(code, PROVER, VERIFIER);
    let mut output = Zeroizing::new([0u8; 80]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        PBKDF_ITERATIONS,
        id,
        &input,
        output.as_mut(),
    );
    let (w0, w1) = spake2p::w0w1_from_pbkdf_output(output.as_slice())
        .map_err(|_| PairingError::CodeRejected)?;
    let (prover, share) = spake2p::Prover::start(binding, PROVER, VERIFIER, &w0, &w1)
        .map_err(|_| PairingError::CodeRejected)?;
    drop((w0, w1, output, input));
    send(
        stream,
        &serde_json::json!({ "type": "prove", "share": URL_SAFE_NO_PAD.encode(share.as_bytes()) }),
    )?;
    let challenge: Challenge = receive(stream).map_err(|_| PairingError::CodeRejected)?;
    if challenge.kind != "verify" {
        return Err(PairingError::CodeRejected);
    }
    let point = spake2p::ShareV::from_bytes(&decode::<65>(&challenge.share)?)
        .map_err(|_| PairingError::CodeRejected)?;
    let tag = spake2p::ConfirmV::from_bytes(&decode::<32>(&challenge.confirmation)?)
        .map_err(|_| PairingError::CodeRejected)?;
    let (confirmation, key) = prover
        .finish(&point, &tag)
        .map_err(|_| PairingError::CodeRejected)?;
    drop(key);
    send(
        stream,
        &serde_json::json!({ "type": "confirm", "confirmation": URL_SAFE_NO_PAD.encode(confirmation.as_bytes()) }),
    )?;
    require_success(stream, "confirm")
}

fn decode<const N: usize>(value: &str) -> Result<[u8; N], PairingError> {
    let decoded: [u8; N] = URL_SAFE_NO_PAD
        .decode(value)
        .map_err(|_| PairingError::CodeRejected)?
        .try_into()
        .map_err(|_| PairingError::CodeRejected)?;
    if URL_SAFE_NO_PAD.encode(decoded) != value {
        return Err(PairingError::CodeRejected);
    }
    Ok(decoded)
}

fn send(stream: &mut PairStream, message: &impl Serialize) -> Result<(), PairingError> {
    let mut frame =
        Zeroizing::new(serde_json::to_vec(message).map_err(|_| PairingError::Unavailable)?);
    if frame.len() >= FRAME_LIMIT {
        return Err(PairingError::Unavailable);
    }
    frame.push(b'\n');
    let io = stream.get_mut();
    io.write_all(&frame)
        .and_then(|()| io.flush())
        .map_err(|_| PairingError::Unavailable)
}

fn receive<T: DeserializeOwned>(stream: &mut PairStream) -> Result<T, PairingError> {
    let mut frame = Vec::new();
    stream
        .take(FRAME_LIMIT as u64)
        .read_until(b'\n', &mut frame)
        .map_err(|_| PairingError::Unavailable)?;
    if frame.last() != Some(&b'\n') {
        return Err(PairingError::Unavailable);
    }
    serde_json::from_slice(&frame).map_err(|_| PairingError::Unavailable)
}

fn require_success(stream: &mut PairStream, kind: &str) -> Result<(), PairingError> {
    let reply: StatusReply = receive(stream)?;
    match (reply.kind == kind, reply.status.as_str()) {
        (true, "ok") => Ok(()),
        (true, "rejected") => Err(PairingError::CodeRejected),
        _ => Err(PairingError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    #[test]
    fn scan_accepts_only_the_displayed_invitation_shape() {
        assert!(valid_scan_code("2345-ABCD"));
        for other in [
            "2345ABCD",
            "2345-abcd",
            "2345-ABCO",
            "2345-ABCD\n",
            "wss://127.0.0.1:7202/voice/2345-ABCD",
        ] {
            assert!(!valid_scan_code(other));
        }
    }

    #[test]
    fn legacy_invitation_reports_rio_update_required() {
        let mut legacy = [0u8; 56];
        legacy[7] = 1;
        let code = format!("kiki1.{}", URL_SAFE_NO_PAD.encode(legacy));
        assert!(matches!(
            normalize_code(&code),
            Err(PairingError::RioUpdateRequired)
        ));
        assert!(matches!(
            normalize_code(&format!("{code}=")),
            Err(PairingError::CodeRejected)
        ));
    }

    #[derive(Deserialize)]
    struct HostFixture {
        address: SocketAddr,
        code: String,
    }

    #[test]
    #[ignore = "requires the isolated Go Rio fixture executable"]
    fn short_code_go_rust_interoperability() {
        let fixture_executable =
            std::env::var_os("KIKI_950_GO_FIXTURE").expect("set Go fixture path");
        let mut child = Command::new(fixture_executable)
            .args([
                "-test.run",
                "^TestShortCodeInteropHost$",
                "-test.timeout",
                "30s",
            ])
            .env("KIKI_950_INTEROP_HOST", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("launch isolated Go fixture");
        let mut input = BufReader::new(child.stdout.take().expect("fixture pipe"));
        let mut line = Zeroizing::new(String::new());
        input.read_line(&mut line).expect("read fixture setup");
        let fixture: HostFixture = serde_json::from_str(&line).expect("decode fixture setup");
        let mut saved = SavedPairings::default();
        let mut wrong = *normalize_code(&fixture.code).unwrap();
        wrong[0] = if wrong[0] == b'A' { b'B' } else { b'A' };
        let wrong = Zeroizing::new(String::from_utf8(wrong.to_vec()).unwrap());
        let device = || Ok([73; 16]);
        assert_eq!(
            saved.pair_from_code(
                fixture.address,
                &wrong,
                "Test device",
                "Kiki Frontend",
                device,
                |_| panic!("wrong code reached local credential storage"),
            ),
            Err(PairingError::CodeRejected),
        );
        assert!(saved.active.is_none());
        assert!(saved.staged.is_none());

        let profile = tempfile::tempdir().unwrap();
        let path = profile.path().join("isolated-pairing.json");
        let mut transitions = Vec::new();
        saved
            .pair_from_code(
                fixture.address,
                &fixture.code.to_ascii_lowercase(),
                "Test device",
                "Kiki Frontend",
                device,
                |state| {
                    transitions.push((state.staged.is_some(), state.active.is_some()));
                    fs::write(&path, serde_json::to_vec(state).unwrap())
                        .map_err(|_| PairingError::Storage)
                },
            )
            .expect("pair with the actual Go TLS host");
        assert_eq!(transitions, [(true, false), (false, true)]);
        drop(saved);
        let stored = Zeroizing::new(fs::read(&path).unwrap());
        let mut reloaded: SavedPairings = serde_json::from_slice(&stored).unwrap();
        assert!(reloaded.staged.is_none());
        let active = reloaded.active.as_ref().expect("activated installation");
        assert_eq!(active.address, fixture.address.to_string());
        drop(
            reconnect(fixture.address, active, device)
                .expect("pinned reconnect with stored credential"),
        );

        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(&[1])
            .expect("request fresh invitation");
        let mut line = Zeroizing::new(String::new());
        input.read_line(&mut line).expect("read fresh invitation");
        let fresh: HostFixture = serde_json::from_str(&line).expect("decode fresh invitation");
        assert_eq!(fixture.address, fresh.address);
        let mut wrong = normalize_code(&fresh.code).unwrap();
        wrong[0] = if wrong[0] == b'A' { b'B' } else { b'A' };
        let wrong = std::str::from_utf8(&wrong[..]).unwrap();
        assert_eq!(
            reloaded.pair_from_code(
                fresh.address,
                wrong,
                "Test device",
                "Kiki Frontend",
                device,
                |_| panic!("wrong fresh code reached existing credential storage"),
            ),
            Err(PairingError::CodeRejected),
        );
        assert!(reloaded.staged.is_none());
        assert!(fs::read(&path).unwrap().as_slice() == stored.as_slice());
        drop(
            reconnect(fixture.address, reloaded.active.as_ref().unwrap(), device)
                .expect("previously active installation reconnects after rejection"),
        );

        child
            .stdin
            .take()
            .unwrap()
            .write_all(&[2])
            .expect("release fixture");
        assert!(child.wait().unwrap().success());
    }
}
