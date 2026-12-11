//! 标准 Noise XX 握手。首次比较摘要代码，后续可核对已经批准的静态设备身份。
use assemble_protocol::remote::secure::{Binding, Channel, MAX_PLAIN_BYTES, Sealed};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use zeroize::Zeroizing;
const CHUNK: usize = 60 * 1024;
#[derive(Debug, thiserror::Error)]
#[error("remote secure channel failed")]
pub struct CryptoError;
pub struct Initiator(snow::HandshakeState);
pub struct Responder(snow::HandshakeState);
pub struct Cipher {
    state: snow::StatelessTransportState,
    binding: Binding,
    nonce: u64,
    code: String,
    peer: [u8; 32],
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message<T> {
    binding: Binding,
    channel: Channel,
    sequence: u32,
    value: T,
}
pub fn generate_identity() -> Result<Zeroizing<[u8; 32]>, CryptoError> {
    let params = "Noise_XX_25519_ChaChaPoly_SHA256"
        .parse()
        .map_err(|_| CryptoError)?;
    let keys = snow::Builder::new(params)
        .generate_keypair()
        .map_err(|_| CryptoError)?;
    let private = Zeroizing::new(keys.private);
    Ok(Zeroizing::new(
        private.as_slice().try_into().map_err(|_| CryptoError)?,
    ))
}

fn handshake(
    host: &str,
    initiator: bool,
    private: &[u8; 32],
) -> Result<snow::HandshakeState, CryptoError> {
    let params = "Noise_XX_25519_ChaChaPoly_SHA256"
        .parse()
        .map_err(|_| CryptoError)?;
    let builder = snow::Builder::new(params);
    let prologue = serde_json::to_vec(&("AssembleRemote/2", host)).map_err(|_| CryptoError)?;
    let builder = builder
        .prologue(&prologue)
        .map_err(|_| CryptoError)?
        .local_private_key(private)
        .map_err(|_| CryptoError)?;
    if initiator {
        builder.build_initiator()
    } else {
        builder.build_responder()
    }
    .map_err(|_| CryptoError)
}
fn write(state: &mut snow::HandshakeState, value: &[u8]) -> Result<Vec<u8>, CryptoError> {
    let mut output = vec![0; 2048];
    let length = state
        .write_message(value, &mut output)
        .map_err(|_| CryptoError)?;
    output.truncate(length);
    Ok(output)
}
fn read(
    state: &mut snow::HandshakeState,
    packet: &[u8],
    expected: &[u8],
) -> Result<(), CryptoError> {
    if packet.len() > 2048 {
        return Err(CryptoError);
    }
    let mut output = [0; 2048];
    let len = state
        .read_message(packet, &mut output)
        .map_err(|_| CryptoError)?;
    if &output[..len] != expected {
        return Err(CryptoError);
    }
    Ok(())
}
fn transport(state: snow::HandshakeState, binding: Binding) -> Result<Cipher, CryptoError> {
    let peer = state
        .get_remote_static()
        .ok_or(CryptoError)?
        .try_into()
        .map_err(|_| CryptoError)?;
    let hash = state.get_handshake_hash();
    let hex = assemble_protocol::primitives::to_hex(hash.get(..12).ok_or(CryptoError)?);
    let code = hex
        .as_bytes()
        .chunks(4)
        .map(|part| std::str::from_utf8(part).map(str::to_owned))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| CryptoError)?
        .join("-");
    Ok(Cipher {
        state: state
            .into_stateless_transport_mode()
            .map_err(|_| CryptoError)?,
        binding,
        nonce: 0,
        code,
        peer,
    })
}
impl Initiator {
    pub fn start(host: &str) -> Result<(Self, Vec<u8>), CryptoError> {
        Self::with_identity(host, &*generate_identity()?)
    }
    pub fn with_identity(host: &str, private: &[u8; 32]) -> Result<(Self, Vec<u8>), CryptoError> {
        let mut state = handshake(host, true, private)?;
        let offer = write(&mut state, &[])?;
        Ok((Self(state), offer))
    }
    pub fn finish(
        mut self,
        binding: Binding,
        response: &[u8],
    ) -> Result<(Cipher, Vec<u8>), CryptoError> {
        let payload = serde_json::to_vec(&binding).map_err(|_| CryptoError)?;
        read(&mut self.0, response, &payload)?;
        let finish = write(&mut self.0, &payload)?;
        Ok((transport(self.0, binding)?, finish))
    }
}
impl Responder {
    pub fn start(binding: &Binding, offer: &[u8]) -> Result<(Self, Vec<u8>), CryptoError> {
        Self::with_identity(binding, offer, &*generate_identity()?)
    }
    pub fn with_identity(
        binding: &Binding,
        offer: &[u8],
        private: &[u8; 32],
    ) -> Result<(Self, Vec<u8>), CryptoError> {
        let mut state = handshake(&binding.host_id, false, private)?;
        read(&mut state, offer, &[])?;
        let payload = serde_json::to_vec(binding).map_err(|_| CryptoError)?;
        let response = write(&mut state, &payload)?;
        Ok((Self(state), response))
    }
    pub fn finish(mut self, binding: Binding, finish: &[u8]) -> Result<Cipher, CryptoError> {
        read(
            &mut self.0,
            finish,
            &serde_json::to_vec(&binding).map_err(|_| CryptoError)?,
        )?;
        transport(self.0, binding)
    }
}
impl Cipher {
    pub fn peer_identity(&self) -> [u8; 32] {
        self.peer
    }
    pub fn code(&self) -> &str {
        &self.code
    }
    pub fn seal<T: Serialize>(
        &mut self,
        channel: Channel,
        sequence: u32,
        value: &T,
    ) -> Result<Sealed, CryptoError> {
        let plain = Zeroizing::new(
            serde_json::to_vec(&Message {
                binding: self.binding.clone(),
                channel,
                sequence,
                value,
            })
            .map_err(|_| CryptoError)?,
        );
        if plain.len() > MAX_PLAIN_BYTES {
            return Err(CryptoError);
        }
        let nonce = self.nonce;
        self.nonce = self
            .nonce
            .checked_add(u64::try_from(plain.len().div_ceil(CHUNK)).map_err(|_| CryptoError)?)
            .ok_or(CryptoError)?;
        let mut chunks = Vec::new();
        for (index, part) in plain.chunks(CHUNK).enumerate() {
            let mut bytes = vec![0; part.len() + 16];
            let len = self
                .state
                .write_message(
                    nonce + u64::try_from(index).map_err(|_| CryptoError)?,
                    part,
                    &mut bytes,
                )
                .map_err(|_| CryptoError)?;
            chunks.push(STANDARD.encode(&bytes[..len]));
        }
        Ok(Sealed { nonce, chunks })
    }
    pub fn open<T: DeserializeOwned>(
        &self,
        packet: &Sealed,
        channel: Channel,
        sequence: u32,
    ) -> Result<T, CryptoError> {
        if !packet.valid() {
            return Err(CryptoError);
        }
        let mut plain = Zeroizing::new(Vec::new());
        for (index, chunk) in packet.chunks.iter().enumerate() {
            let bytes = STANDARD.decode(chunk).map_err(|_| CryptoError)?;
            if bytes.len() > CHUNK + 16 {
                return Err(CryptoError);
            }
            let mut output = Zeroizing::new(vec![0; CHUNK]);
            let nonce = packet
                .nonce
                .checked_add(u64::try_from(index).map_err(|_| CryptoError)?)
                .ok_or(CryptoError)?;
            let len = self
                .state
                .read_message(nonce, &bytes, &mut output)
                .map_err(|_| CryptoError)?;
            plain.extend_from_slice(&output[..len]);
            if plain.len() > MAX_PLAIN_BYTES {
                return Err(CryptoError);
            }
        }
        let result: Message<T> = serde_json::from_slice(&plain).map_err(|_| CryptoError)?;
        if result.binding != self.binding
            || result.channel != channel
            || result.sequence != sequence
        {
            return Err(CryptoError);
        }
        Ok(result.value)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn pair() -> (Cipher, Cipher) {
        let binding = Binding {
            session_id: "session".into(),
            controller_id: "controller".into(),
            host_id: "host".into(),
        };
        let (initiator, offer) = Initiator::start("host").unwrap();
        let (responder, response) = Responder::start(&binding, &offer).unwrap();
        let (controller, finish) = initiator.finish(binding.clone(), &response).unwrap();
        let host = responder.finish(binding, &finish).unwrap();
        (controller, host)
    }
    #[test]
    fn device_identity_is_stable_but_each_session_uses_fresh_keys_and_changed_peers_differ() {
        let controller = generate_identity().unwrap();
        let host = generate_identity().unwrap();
        let connect = |controller: &[u8; 32], host: &[u8; 32]| {
            let binding = Binding {
                session_id: "session".into(),
                controller_id: "controller".into(),
                host_id: "host".into(),
            };
            let (initiator, offer) = Initiator::with_identity("host", controller).unwrap();
            let (responder, response) = Responder::with_identity(&binding, &offer, host).unwrap();
            let (controller, finish) = initiator.finish(binding.clone(), &response).unwrap();
            let host = responder.finish(binding, &finish).unwrap();
            assert_eq!(controller.code(), host.code());
            (controller, host, offer)
        };
        let (first_controller, first_host, first_offer) = connect(&controller, &host);
        let (second_controller, second_host, second_offer) = connect(&controller, &host);
        assert_eq!(
            first_controller.peer_identity(),
            second_controller.peer_identity()
        );
        assert_eq!(first_host.peer_identity(), second_host.peer_identity());
        assert_ne!(first_offer, second_offer);
        assert_ne!(first_controller.code(), second_controller.code());
        let (changed_controller, changed_host, _) = connect(&generate_identity().unwrap(), &host);
        assert_eq!(
            first_controller.peer_identity(),
            changed_controller.peer_identity()
        );
        assert_ne!(first_host.peer_identity(), changed_host.peer_identity());
    }
    #[test]
    fn authenticated_chunks_bind_session_direction_type_and_sequence() {
        let (mut controller, host) = pair();
        assert_eq!(controller.code(), host.code());
        assert_eq!(controller.code().len(), 29);
        let value = "private".repeat(25_000);
        let packet = controller.seal(Channel::Frame, 1, &value).unwrap();
        assert!(packet.chunks.len() > 1);
        assert_eq!(
            host.open::<String>(&packet, Channel::Frame, 1).unwrap(),
            value
        );
        assert!(host.open::<String>(&packet, Channel::Input, 1).is_err());
        assert!(host.open::<String>(&packet, Channel::Frame, 2).is_err());
        assert!(
            controller
                .open::<String>(&packet, Channel::Frame, 1)
                .is_err()
        );
        let (_, other) = pair();
        assert!(other.open::<String>(&packet, Channel::Frame, 1).is_err());
        let mut truncated = packet.clone();
        truncated.chunks.pop();
        assert!(host.open::<String>(&truncated, Channel::Frame, 1).is_err());
        let mut changed = packet.clone();
        let replacement = if changed.chunks[0].starts_with('A') {
            "B"
        } else {
            "A"
        };
        changed.chunks[0].replace_range(..1, replacement);
        assert!(host.open::<String>(&changed, Channel::Frame, 1).is_err());
        let mut tampered = packet;
        tampered.nonce += 1;
        assert!(host.open::<String>(&tampered, Channel::Frame, 1).is_err());
    }
}
