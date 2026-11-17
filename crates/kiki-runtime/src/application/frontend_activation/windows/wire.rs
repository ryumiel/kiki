//! Fixed records for the private Windows Frontend activation channel.
//!
//! Framing must be checked against the native message boundary before these
//! decoders are called; a buffered stream read cannot establish that boundary.

const MAGIC: [u8; 4] = *b"KFAW";
const VERSION: u8 = 1;
const SHOW: u8 = 1;
const REQUEST_LEN: usize = 30;
const REPLY_LEN: usize = 23;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Request {
    pub nonce: [u8; 16],
    pub expires_at: u64,
}

impl Request {
    pub fn encode(&self) -> [u8; REQUEST_LEN] {
        let mut bytes = [0; REQUEST_LEN];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4] = VERSION;
        bytes[5] = SHOW;
        bytes[6..22].copy_from_slice(&self.nonce);
        bytes[22..].copy_from_slice(&self.expires_at.to_le_bytes());
        bytes
    }

    /// `now` and `max_future` use the same boot-relative millisecond clock.
    pub fn decode(bytes: &[u8], now: u64, max_future: u64) -> Option<Self> {
        if bytes.len() != REQUEST_LEN
            || bytes[..4] != MAGIC
            || bytes[4] != VERSION
            || bytes[5] != SHOW
        {
            return None;
        }
        let nonce = bytes[6..22].try_into().ok()?;
        let expires_at = u64::from_le_bytes(bytes[22..].try_into().ok()?);
        if expires_at <= now || expires_at - now > max_future {
            return None;
        }
        Some(Self { nonce, expires_at })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Reply {
    pub nonce: [u8; 16],
    pub accepted: bool,
}

impl Reply {
    pub fn encode(&self) -> [u8; REPLY_LEN] {
        let mut bytes = [0; REPLY_LEN];
        bytes[..4].copy_from_slice(&MAGIC);
        bytes[4] = VERSION;
        bytes[5] = SHOW;
        bytes[6..22].copy_from_slice(&self.nonce);
        bytes[22] = u8::from(self.accepted);
        bytes
    }

    pub fn decode(bytes: &[u8], expected_nonce: &[u8; 16]) -> Option<Self> {
        if bytes.len() != REPLY_LEN
            || bytes[..4] != MAGIC
            || bytes[4] != VERSION
            || bytes[5] != SHOW
            || &bytes[6..22] != expected_nonce
        {
            return None;
        }
        let accepted = match bytes[22] {
            0 => false,
            1 => true,
            _ => return None,
        };
        Some(Self {
            nonce: *expected_nonce,
            accepted,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_requires_exact_record_and_live_bounded_expiry() {
        let request = Request {
            nonce: [7; 16],
            expires_at: 150,
        };
        let bytes = request.encode();
        assert_eq!(Request::decode(&bytes, 100, 50), Some(request));
        assert!(Request::decode(&bytes, 150, 50).is_none());
        assert!(Request::decode(&bytes, 99, 50).is_none());
        assert!(Request::decode(&bytes[..29], 100, 50).is_none());
        let mut excess = bytes.to_vec();
        excess.push(0);
        assert!(Request::decode(&excess, 100, 50).is_none());
        for index in 0..6 {
            let mut bad = bytes;
            bad[index] ^= 0x80;
            assert!(Request::decode(&bad, 100, 50).is_none());
        }
    }

    #[test]
    fn reply_requires_matching_nonce_and_known_result() {
        for accepted in [false, true] {
            let reply = Reply {
                nonce: [9; 16],
                accepted,
            };
            let bytes = reply.encode();
            assert_eq!(Reply::decode(&bytes, &[9; 16]), Some(reply));
            assert!(Reply::decode(&bytes, &[8; 16]).is_none());
            assert!(Reply::decode(&bytes[..22], &[9; 16]).is_none());
            let mut bad = bytes;
            bad[22] = 2;
            assert!(Reply::decode(&bad, &[9; 16]).is_none());
            let mut excess = bytes.to_vec();
            excess.push(0);
            assert!(Reply::decode(&excess, &[9; 16]).is_none());
        }
    }
}
