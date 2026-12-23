//! One v4 binary voice message (contracts/rio-voice-v4.json).
//! Direction, leases, continuity and final counts belong to the session.

const HEADER: usize = 25;
pub const MAX_SAMPLES: usize = 480;
pub const MAX_FRAME_BYTES: usize = HEADER + 2 * MAX_SAMPLES;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Input = 1,
    Output = 2,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Frame {
    pub kind: Kind,
    pub operation_id: String,
    pub stream_id: u32,
    pub start_sample: u32,
    pub samples: Vec<i16>,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("truncated PCM header")]
    Header,
    #[error("unknown PCM kind")]
    Kind,
    #[error("expected 32 lowercase hexadecimal digits")]
    OperationId,
    #[error("expected a positive 31-bit stream ID")]
    StreamId,
    #[error("expected a 31-bit sample offset")]
    Offset,
    #[error("expected 1–480 complete PCM samples")]
    Payload,
}

fn validate(stream_id: u32, start_sample: u32, count: usize) -> Result<(), Error> {
    if !(1..=i32::MAX as u32).contains(&stream_id) {
        return Err(Error::StreamId);
    }
    if start_sample > i32::MAX as u32 {
        return Err(Error::Offset);
    }
    if !(1..=MAX_SAMPLES).contains(&count) {
        return Err(Error::Payload);
    }
    Ok(())
}

impl Frame {
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        validate(self.stream_id, self.start_sample, self.samples.len())?;
        if self.operation_id.len() != 32
            || !self
                .operation_id
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(Error::OperationId);
        }
        let operation =
            u128::from_str_radix(&self.operation_id, 16).map_err(|_| Error::OperationId)?;
        let mut bytes = Vec::with_capacity(HEADER + 2 * self.samples.len());
        bytes.push(self.kind as u8);
        bytes.extend(operation.to_be_bytes());
        bytes.extend(self.stream_id.to_le_bytes());
        bytes.extend(self.start_sample.to_le_bytes());
        for sample in &self.samples {
            bytes.extend(sample.to_le_bytes());
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let (header, payload) = bytes.split_at_checked(HEADER).ok_or(Error::Header)?;
        let kind = match header[0] {
            1 => Kind::Input,
            2 => Kind::Output,
            _ => return Err(Error::Kind),
        };
        let operation = u128::from_be_bytes(header[1..17].try_into().map_err(|_| Error::Header)?);
        let stream_id = u32::from_le_bytes(header[17..21].try_into().map_err(|_| Error::Header)?);
        let start_sample =
            u32::from_le_bytes(header[21..25].try_into().map_err(|_| Error::Header)?);
        let (samples, remainder) = payload.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err(Error::Payload);
        }
        validate(stream_id, start_sample, samples.len())?;
        Ok(Self {
            kind,
            operation_id: format!("{operation:032x}"),
            stream_id,
            start_sample,
            samples: samples.iter().copied().map(i16::from_le_bytes).collect(),
        })
    }
}
