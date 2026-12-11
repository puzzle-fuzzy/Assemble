//! 配对身份与批准只存钥匙串；来源、本机设备和对端身份共同决定是否可以复用。
use crate::secret::{Result, SecretError, SecretKey, SecretStore, SecretString};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerStatus {
    Unknown,
    Changed,
    Pinned,
    Approved,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    local: [u8; 32],
    identity: [u8; 32],
    approved: bool,
}

pub struct RemoteIdentity {
    store: Arc<dyn SecretStore>,
    origin: String,
    device: String,
    private: Zeroizing<[u8; 32]>,
}

impl RemoteIdentity {
    pub fn device_id(&self) -> &str {
        &self.device
    }
    pub fn load_or_create(
        store: Arc<dyn SecretStore>,
        origin: &str,
        device: &str,
        generate: impl FnOnce() -> Result<Zeroizing<[u8; 32]>>,
    ) -> Result<Self> {
        let key = SecretKey::new(format!("assemble.remote-identity:{origin}"), device);
        let private = if let Some(saved) = store.get(&key)? {
            let text = saved.expose().as_bytes();
            if text.len() != 64 {
                return Err(SecretError::Rejected);
            }
            let mut private = Zeroizing::new([0; 32]);
            for (index, pair) in text.as_chunks::<2>().0.iter().enumerate() {
                let pair = std::str::from_utf8(pair).map_err(|_| SecretError::Rejected)?;
                private[index] = u8::from_str_radix(pair, 16).map_err(|_| SecretError::Rejected)?;
            }
            private
        } else {
            let private = generate()?;
            store.put(
                &key,
                &SecretString::new(assemble_protocol::primitives::to_hex(private.as_ref())),
            )?;
            private
        };
        Ok(Self {
            store,
            origin: origin.into(),
            device: device.into(),
            private,
        })
    }

    pub fn private_key(&self) -> Zeroizing<[u8; 32]> {
        self.private.clone()
    }

    fn key(&self, peer: &str) -> SecretKey {
        SecretKey::new(
            format!("assemble.remote-approval:{}", self.origin),
            format!("{}:{peer}", self.device),
        )
    }

    fn local(&self) -> [u8; 32] {
        Sha256::digest(self.private.as_ref()).into()
    }

    pub fn status(&self, peer: &str, identity: [u8; 32]) -> Result<PeerStatus> {
        let Some(saved) = self.store.get(&self.key(peer))? else {
            return Ok(PeerStatus::Unknown);
        };
        let saved: Peer =
            serde_json::from_str(saved.expose()).map_err(|_| SecretError::Rejected)?;
        Ok(
            if saved.local != self.local() || saved.identity != identity {
                PeerStatus::Changed
            } else if saved.approved {
                PeerStatus::Approved
            } else {
                PeerStatus::Pinned
            },
        )
    }

    /// 控制端只钉住已经人工核对过的被控端身份，不因此授予反向控制权。
    pub fn pin(&self, peer: &str, identity: [u8; 32]) -> Result<()> {
        match self.status(peer, identity)? {
            PeerStatus::Changed => Err(SecretError::Denied),
            PeerStatus::Unknown => self.save(peer, identity, false),
            PeerStatus::Pinned | PeerStatus::Approved => Ok(()),
        }
    }

    /// 仅明确批准操作能替换旧身份并授予未来的控制权。
    pub fn approve(&self, peer: &str, identity: [u8; 32]) -> Result<()> {
        self.save(peer, identity, true)
    }

    fn save(&self, peer: &str, identity: [u8; 32], approved: bool) -> Result<()> {
        let value = Peer {
            local: self.local(),
            identity,
            approved,
        };
        self.store.put(
            &self.key(peer),
            &SecretString::new(serde_json::to_string(&value).map_err(|_| SecretError::Rejected)?),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::MemorySecretStore;

    fn load(store: Arc<dyn SecretStore>, origin: &str, device: &str) -> RemoteIdentity {
        RemoteIdentity::load_or_create(store, origin, device, || Ok(Zeroizing::new([7; 32])))
            .unwrap()
    }

    #[test]
    fn approval_survives_restart_but_is_bound_to_origin_devices_and_both_identities() {
        let store = Arc::new(MemorySecretStore::new());
        let identity = load(store.clone(), "https://one.example", "host");
        assert_eq!(
            identity.status("controller", [1; 32]).unwrap(),
            PeerStatus::Unknown
        );
        identity.approve("controller", [1; 32]).unwrap();
        let restored = load(store.clone(), "https://one.example", "host");
        assert_eq!(*restored.private_key(), [7; 32]);
        assert_eq!(
            restored.status("controller", [1; 32]).unwrap(),
            PeerStatus::Approved
        );
        assert_eq!(
            restored.status("controller", [2; 32]).unwrap(),
            PeerStatus::Changed
        );
        assert_eq!(
            restored.status("other", [1; 32]).unwrap(),
            PeerStatus::Unknown
        );
        assert_eq!(
            load(store.clone(), "https://two.example", "host")
                .status("controller", [1; 32])
                .unwrap(),
            PeerStatus::Unknown
        );
        assert_eq!(
            load(store.clone(), "https://one.example", "other-host")
                .status("controller", [1; 32])
                .unwrap(),
            PeerStatus::Unknown
        );
        store
            .delete(&SecretKey::new(
                "assemble.remote-identity:https://one.example",
                "host",
            ))
            .unwrap();
        let rotated = RemoteIdentity::load_or_create(store, "https://one.example", "host", || {
            Ok(Zeroizing::new([8; 32]))
        })
        .unwrap();
        assert_eq!(
            rotated.status("controller", [1; 32]).unwrap(),
            PeerStatus::Changed
        );
    }

    #[test]
    fn pinning_does_not_grant_reverse_control_or_silently_replace_a_changed_peer() {
        let identity = load(
            Arc::new(MemorySecretStore::new()),
            "https://one.example",
            "controller",
        );
        identity.pin("host", [1; 32]).unwrap();
        assert_eq!(
            identity.status("host", [1; 32]).unwrap(),
            PeerStatus::Pinned
        );
        assert!(identity.pin("host", [2; 32]).is_err());
        identity.approve("host", [2; 32]).unwrap();
        identity.pin("host", [2; 32]).unwrap();
        assert_eq!(
            identity.status("host", [2; 32]).unwrap(),
            PeerStatus::Approved
        );
    }
}
