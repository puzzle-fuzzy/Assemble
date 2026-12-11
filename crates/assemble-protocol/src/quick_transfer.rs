//! 匿名网页快传只交换短期会话信息与密文，不复用账户或设备令牌。

use serde::{Deserialize, Serialize};

pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_BATCH_FRAMES: usize = 8;
pub const CHUNK_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkConfig {
    pub stun_urls: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Sender,
    Receiver,
}

impl Role {
    pub const fn index(self) -> usize {
        match self {
            Self::Sender => 0,
            Self::Receiver => 1,
        }
    }
    #[must_use]
    pub const fn other(self) -> Self {
        match self {
            Self::Sender => Self::Receiver,
            Self::Receiver => Self::Sender,
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sender => "sender",
            Self::Receiver => "receiver",
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InvitationProof {
    pub proof: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Session {
    pub room_id: String,
    pub role: Role,
    pub paired: bool,
    pub expires_in_seconds: u64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FrameKind {
    Signal,
    Data,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Frame {
    pub sequence: u64,
    pub kind: FrameKind,
    pub payload: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Batch {
    pub frames: Vec<Frame>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Poll {
    pub paired: bool,
    pub peer_present: bool,
    pub expires_in_seconds: u64,
    pub frames: Vec<Frame>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_samples_pin_wire_names_and_bounds_without_credentials() {
        let samples: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/quick-transfer.json")).unwrap();
        for name in ["sender", "receiver"] {
            let value: Session = serde_json::from_value(samples[name].clone()).unwrap();
            assert_eq!(serde_json::to_value(value).unwrap(), samples[name]);
        }
        let value: Poll = serde_json::from_value(samples["poll"].clone()).unwrap();
        assert_eq!(serde_json::to_value(value).unwrap(), samples["poll"]);
        let value: NetworkConfig = serde_json::from_value(samples["network"].clone()).unwrap();
        assert_eq!(serde_json::to_value(value).unwrap(), samples["network"]);
        assert_eq!(samples["chunkBytes"], CHUNK_BYTES);
        assert_eq!(samples["maxFrameBytes"], MAX_FRAME_BYTES);
        assert_eq!(samples["maxBatchFrames"], MAX_BATCH_FRAMES);
    }
}
