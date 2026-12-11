//! 与 HTTP 和文件系统无关的匿名快传会话；内容只存在有界的短期密文信箱中。
#![cfg_attr(test, allow(clippy::pedantic))]

#[cfg(test)]
mod tests;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use assemble_protocol::quick_transfer::{
    Batch, Frame, MAX_BATCH_FRAMES, MAX_FRAME_BYTES, Poll, Role, Session,
};
use assemble_store::secret::SecretString;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

pub const INVITE_TTL: Duration = Duration::from_mins(10);
pub const SESSION_TTL: Duration = Duration::from_hours(24);
pub const IDLE_TTL: Duration = Duration::from_mins(2);
const MAX_ROOMS: usize = 128;
const MAX_ROOM_BYTES: usize = 1024 * 1024;
const MAX_ROOM_FRAMES: usize = 128;
const MAX_GLOBAL_BYTES: usize = 16 * 1024 * 1024;
const MAX_RATE_KEYS: usize = 4096;
const RATE_WINDOW: Duration = Duration::from_mins(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the quick transfer request is invalid")]
    Invalid,
    #[error("the quick transfer session is unavailable")]
    Expired,
    #[error("the quick transfer authorization is invalid")]
    Forbidden,
    #[error("the invitation has already been claimed")]
    Claimed,
    #[error("the quick transfer peer is not ready")]
    NotReady,
    #[error("the quick transfer sequence conflicts")]
    Conflict,
    #[error("the quick transfer queue is full")]
    Backpressure,
    #[error("the quick transfer request rate is too high")]
    RateLimited,
    #[error("the quick transfer service is at capacity")]
    Capacity,
    #[error("the system random source is unavailable")]
    Unavailable,
}

pub struct Lease {
    pub session: Session,
    pub credential: SecretString,
}

struct Peer {
    credential: [u8; 32],
    seen: Instant,
    inbox: VecDeque<Frame>,
    delivered: u64,
    sent: u64,
    last_batch: Option<(u64, u64, [u8; 32])>,
    polling: Arc<Semaphore>,
}

pub struct Subscription {
    pub wake: Arc<Notify>,
    // 请求完成或被取消就释放名额；应用退出仍显式 clear 全部房间。
    _permit: OwnedSemaphorePermit,
}

struct Room {
    invitation: [u8; 32],
    created: Instant,
    peers: [Option<Peer>; 2],
    wake: Arc<Notify>,
}

impl Room {
    fn expired(&self, now: Instant) -> bool {
        let age = now.saturating_duration_since(self.created);
        if self.peers[1].is_none() {
            age >= INVITE_TTL
        } else {
            age >= SESSION_TTL
                || self
                    .peers
                    .iter()
                    .flatten()
                    .any(|peer| now.saturating_duration_since(peer.seen) >= IDLE_TTL)
        }
    }

    fn remaining(&self, now: Instant) -> u64 {
        let limit = if self.peers[1].is_some() {
            SESSION_TTL
        } else {
            INVITE_TTL
        };
        limit
            .saturating_sub(now.saturating_duration_since(self.created))
            .as_secs()
    }

    fn bytes(&self) -> usize {
        self.peers
            .iter()
            .flatten()
            .flat_map(|peer| &peer.inbox)
            .map(|frame| frame.payload.len())
            .sum()
    }
}

#[derive(Default)]
struct Inner {
    rooms: HashMap<String, Room>,
    rates: HashMap<String, (Instant, u16)>,
    bytes: usize,
}

/// Debug 只给固定名称，避免未来的日志意外展开密文、标识和摘要。
#[derive(Default)]
pub struct Rooms(Mutex<Inner>);

impl std::fmt::Debug for Rooms {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("QuickTransferRooms")
    }
}

fn digest(value: &[u8]) -> [u8; 32] {
    Sha256::digest(value).into()
}

fn random<const N: usize>() -> Result<String, Error> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn peer(token: &str, now: Instant) -> Peer {
    Peer {
        credential: digest(token.as_bytes()),
        seen: now,
        inbox: VecDeque::new(),
        delivered: 0,
        sent: 0,
        last_batch: None,
        polling: Arc::new(Semaphore::new(1)),
    }
}

fn check_proof(proof: &str) -> Result<(), Error> {
    if proof.len() != 64 || !proof.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(Error::Invalid);
    }
    Ok(())
}

impl Inner {
    fn sweep(&mut self, now: Instant) {
        self.rooms.retain(|_, room| {
            if room.expired(now) {
                room.wake.notify_waiters();
                false
            } else {
                true
            }
        });
        self.bytes = self.rooms.values().map(Room::bytes).sum();
        self.rates
            .retain(|_, (start, _)| now.saturating_duration_since(*start) < RATE_WINDOW);
    }

    fn admit(&mut self, source: &str, now: Instant) -> Result<(), Error> {
        if self.rates.len() >= MAX_RATE_KEYS && !self.rates.contains_key(source) {
            return Err(Error::Capacity);
        }
        let (_, count) = self.rates.entry(source.to_owned()).or_insert((now, 0));
        if *count >= 30 {
            return Err(Error::RateLimited);
        }
        *count += 1;
        Ok(())
    }

    fn authorized(
        &mut self,
        id: &str,
        role: Role,
        token: &str,
        now: Instant,
    ) -> Result<&mut Room, Error> {
        let room = self.rooms.get_mut(id).ok_or(Error::Expired)?;
        let owner = room.peers[role.index()].as_mut().ok_or(Error::Forbidden)?;
        if !bool::from(owner.credential.ct_eq(&digest(token.as_bytes()))) {
            return Err(Error::Forbidden);
        }
        owner.seen = now;
        Ok(room)
    }
}

impl Rooms {
    pub fn clear(&self) {
        let mut inner = self.lock();
        for room in inner.rooms.values() {
            room.wake.notify_waiters();
        }
        inner.rooms.clear();
        inner.rates.clear();
        inner.bytes = 0;
    }
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn sweep(&self) {
        self.lock().sweep(Instant::now());
    }

    pub fn create(&self, proof: &str, source: &str, now: Instant) -> Result<Lease, Error> {
        check_proof(proof)?;
        let id = random::<16>()?;
        let token = random::<32>()?;
        let mut inner = self.lock();
        inner.sweep(now);
        inner.admit(source, now)?;
        if inner.rooms.len() >= MAX_ROOMS {
            return Err(Error::Capacity);
        }
        if inner.rooms.contains_key(&id) {
            return Err(Error::Unavailable);
        }
        inner.rooms.insert(
            id.clone(),
            Room {
                invitation: digest(proof.as_bytes()),
                created: now,
                peers: [Some(peer(&token, now)), None],
                wake: Arc::new(Notify::new()),
            },
        );
        Ok(Lease {
            session: Session {
                room_id: id,
                role: Role::Sender,
                paired: false,
                expires_in_seconds: INVITE_TTL.as_secs(),
            },
            credential: SecretString::new(token),
        })
    }

    pub fn join(&self, id: &str, proof: &str, source: &str, now: Instant) -> Result<Lease, Error> {
        check_proof(proof)?;
        let token = random::<32>()?;
        let mut inner = self.lock();
        inner.sweep(now);
        inner.admit(source, now)?;
        let room = inner.rooms.get_mut(id).ok_or(Error::Expired)?;
        if !bool::from(room.invitation.ct_eq(&digest(proof.as_bytes()))) {
            return Err(Error::Forbidden);
        }
        if room.peers[1].is_some() {
            return Err(Error::Claimed);
        }
        room.peers[1] = Some(peer(&token, now));
        room.peers[0].as_mut().ok_or(Error::Expired)?.seen = now;
        room.wake.notify_waiters();
        Ok(Lease {
            session: Session {
                room_id: id.to_owned(),
                role: Role::Receiver,
                paired: true,
                expires_in_seconds: room.remaining(now),
            },
            credential: SecretString::new(token),
        })
    }

    pub fn watch(
        &self,
        id: &str,
        role: Role,
        token: &str,
        now: Instant,
    ) -> Result<Subscription, Error> {
        let mut inner = self.lock();
        inner.sweep(now);
        let room = inner.authorized(id, role, token, now)?;
        let peer = room.peers[role.index()].as_ref().ok_or(Error::Forbidden)?;
        let permit = Arc::clone(&peer.polling)
            .try_acquire_owned()
            .map_err(|_| Error::Backpressure)?;
        Ok(Subscription {
            wake: Arc::clone(&room.wake),
            _permit: permit,
        })
    }

    pub fn post(
        &self,
        id: &str,
        role: Role,
        token: &str,
        batch: &Batch,
        now: Instant,
    ) -> Result<(), Error> {
        if batch.frames.is_empty()
            || batch.frames.len() > MAX_BATCH_FRAMES
            || batch
                .frames
                .iter()
                .any(|frame| frame.payload.is_empty() || frame.payload.len() > MAX_FRAME_BYTES)
        {
            return Err(Error::Invalid);
        }
        let encoded = serde_json::to_vec(batch).map_err(|_| Error::Invalid)?;
        let fingerprint = digest(&encoded);
        let first = batch.frames.first().ok_or(Error::Invalid)?.sequence;
        let last = batch.frames.last().ok_or(Error::Invalid)?.sequence;
        let added: usize = batch.frames.iter().map(|frame| frame.payload.len()).sum();
        let mut inner = self.lock();
        inner.sweep(now);
        let global_bytes = inner.bytes;
        let room = inner.authorized(id, role, token, now)?;
        let owner = room.peers[role.index()].as_ref().ok_or(Error::Forbidden)?;
        if owner.last_batch == Some((first, last, fingerprint)) {
            return Ok(());
        }
        let mut expected = owner.sent.checked_add(1).ok_or(Error::Conflict)?;
        for frame in &batch.frames {
            if frame.sequence != expected {
                return Err(Error::Conflict);
            }
            expected = expected.checked_add(1).ok_or(Error::Conflict)?;
        }
        if room.peers[role.other().index()].is_none() {
            return Err(Error::NotReady);
        }
        if room.bytes().saturating_add(added) > MAX_ROOM_BYTES
            || global_bytes.saturating_add(added) > MAX_GLOBAL_BYTES
            || room
                .peers
                .iter()
                .flatten()
                .map(|peer| peer.inbox.len())
                .sum::<usize>()
                + batch.frames.len()
                > MAX_ROOM_FRAMES
        {
            return Err(Error::Backpressure);
        }
        let owner = room.peers[role.index()].as_mut().ok_or(Error::Forbidden)?;
        owner.sent = last;
        owner.last_batch = Some((first, last, fingerprint));
        room.peers[role.other().index()]
            .as_mut()
            .ok_or(Error::NotReady)?
            .inbox
            .extend(batch.frames.iter().cloned());
        room.wake.notify_waiters();
        inner.bytes += added;
        Ok(())
    }

    pub fn poll(
        &self,
        id: &str,
        role: Role,
        token: &str,
        after: u64,
        now: Instant,
    ) -> Result<Poll, Error> {
        let mut inner = self.lock();
        inner.sweep(now);
        let room = inner.authorized(id, role, token, now)?;
        let remaining = room.remaining(now);
        let paired = room.peers[1].is_some();
        let peer_present = room.peers[role.other().index()]
            .as_ref()
            .is_some_and(|peer| now.saturating_duration_since(peer.seen) < Duration::from_secs(60));
        let owner = room.peers[role.index()].as_mut().ok_or(Error::Forbidden)?;
        if after > owner.delivered {
            return Err(Error::Conflict);
        }
        let mut removed = 0;
        while owner
            .inbox
            .front()
            .is_some_and(|frame| frame.sequence <= after)
        {
            removed += owner.inbox.pop_front().ok_or(Error::Invalid)?.payload.len();
        }
        let frames: Vec<_> = owner.inbox.iter().take(16).cloned().collect();
        if let Some(last) = frames.last() {
            owner.delivered = owner.delivered.max(last.sequence);
        }
        inner.bytes -= removed;
        Ok(Poll {
            paired,
            peer_present,
            expires_in_seconds: remaining,
            frames,
        })
    }

    pub fn close(&self, id: &str, role: Role, token: &str, now: Instant) -> Result<(), Error> {
        let mut inner = self.lock();
        inner.sweep(now);
        inner.authorized(id, role, token, now)?;
        let room = inner.rooms.remove(id).ok_or(Error::Expired)?;
        inner.bytes -= room.bytes();
        room.wake.notify_waiters();
        Ok(())
    }
}
