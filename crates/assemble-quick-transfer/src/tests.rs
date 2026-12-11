use super::*;
use assemble_protocol::quick_transfer::FrameKind;

fn pair(rooms: &Rooms, source: &str, now: Instant) -> (Lease, Lease) {
    let proof = "1".repeat(64);
    let sender = rooms.create(&proof, source, now).unwrap();
    let receiver = rooms
        .join(&sender.session.room_id, &proof, source, now)
        .unwrap();
    (sender, receiver)
}

fn batch(first: u64, count: usize, bytes: usize) -> Batch {
    Batch {
        frames: (0..count)
            .map(|offset| Frame {
                sequence: first + u64::try_from(offset).unwrap(),
                kind: FrameKind::Data,
                payload: "x".repeat(bytes),
            })
            .collect(),
    }
}

#[test]
fn invitations_and_each_role_require_their_own_credentials() {
    let rooms = Rooms::default();
    let now = Instant::now();
    let sender = rooms.create(&"1".repeat(64), "source", now).unwrap();
    let id = &sender.session.room_id;
    assert_eq!(
        rooms.join(id, &"2".repeat(64), "source", now).err(),
        Some(Error::Forbidden)
    );
    let receiver = rooms.join(id, &"1".repeat(64), "source", now).unwrap();
    assert_eq!(
        rooms.join(id, &"1".repeat(64), "source", now).err(),
        Some(Error::Claimed)
    );
    assert_eq!(
        rooms
            .poll(id, Role::Receiver, sender.credential.expose(), 0, now)
            .err(),
        Some(Error::Forbidden)
    );
    assert_eq!(
        rooms
            .poll(id, Role::Sender, receiver.credential.expose(), 0, now)
            .err(),
        Some(Error::Forbidden)
    );
    assert!(
        rooms
            .poll(id, Role::Sender, sender.credential.expose(), 0, now)
            .unwrap()
            .paired
    );
    assert_eq!(format!("{rooms:?}"), "QuickTransferRooms");
}

#[test]
fn batches_are_atomic_ordered_idempotent_and_only_pruned_after_acknowledgement() {
    let rooms = Rooms::default();
    let now = Instant::now();
    let (sender, receiver) = pair(&rooms, "source", now);
    let id = &sender.session.room_id;
    let mut wrong = batch(1, 2, 5);
    wrong.frames[1].sequence = 3;
    assert_eq!(
        rooms.post(id, Role::Sender, sender.credential.expose(), &wrong, now),
        Err(Error::Conflict)
    );
    assert!(
        rooms
            .poll(id, Role::Receiver, receiver.credential.expose(), 0, now)
            .unwrap()
            .frames
            .is_empty()
    );
    let valid = batch(1, 2, 5);
    rooms
        .post(id, Role::Sender, sender.credential.expose(), &valid, now)
        .unwrap();
    rooms
        .post(id, Role::Sender, sender.credential.expose(), &valid, now)
        .unwrap();
    let first = rooms
        .poll(id, Role::Receiver, receiver.credential.expose(), 0, now)
        .unwrap();
    assert_eq!(first.frames.len(), 2);
    assert_eq!(
        rooms
            .poll(id, Role::Receiver, receiver.credential.expose(), 0, now)
            .unwrap()
            .frames
            .len(),
        2
    );
    let mut replacement = batch(1, 2, 5);
    replacement.frames[0].payload = "other".into();
    assert_eq!(
        rooms.post(
            id,
            Role::Sender,
            sender.credential.expose(),
            &replacement,
            now
        ),
        Err(Error::Conflict)
    );
    assert_eq!(
        rooms
            .poll(id, Role::Receiver, receiver.credential.expose(), 3, now)
            .err(),
        Some(Error::Conflict)
    );
    assert!(
        rooms
            .poll(id, Role::Receiver, receiver.credential.expose(), 2, now)
            .unwrap()
            .frames
            .is_empty()
    );
    assert_eq!(rooms.lock().bytes, 0);
}

#[test]
fn queued_bytes_are_bounded_and_ack_or_close_releases_real_reservations() {
    let rooms = Rooms::default();
    let now = Instant::now();
    let (sender, receiver) = pair(&rooms, "source", now);
    let id = &sender.session.room_id;
    for first in [1, 9] {
        rooms
            .post(
                id,
                Role::Sender,
                sender.credential.expose(),
                &batch(first, 8, MAX_FRAME_BYTES),
                now,
            )
            .unwrap();
    }
    assert_eq!(
        rooms.post(
            id,
            Role::Sender,
            sender.credential.expose(),
            &batch(17, 1, 1),
            now
        ),
        Err(Error::Backpressure)
    );
    assert_eq!(
        rooms
            .poll(id, Role::Receiver, receiver.credential.expose(), 0, now)
            .unwrap()
            .frames
            .len(),
        16
    );
    rooms
        .poll(id, Role::Receiver, receiver.credential.expose(), 16, now)
        .unwrap();
    rooms
        .post(
            id,
            Role::Sender,
            sender.credential.expose(),
            &batch(17, 1, 1),
            now,
        )
        .unwrap();
    assert_eq!(rooms.lock().bytes, 1);
    rooms
        .close(id, Role::Receiver, receiver.credential.expose(), now)
        .unwrap();
    assert_eq!(rooms.lock().bytes, 0);
    assert_eq!(
        rooms
            .poll(id, Role::Sender, sender.credential.expose(), 0, now)
            .err(),
        Some(Error::Expired)
    );
}

#[test]
fn global_backpressure_does_not_turn_into_unbounded_anonymous_storage() {
    let rooms = Rooms::default();
    let now = Instant::now();
    let mut pairs = Vec::new();
    for index in 0..17 {
        pairs.push(pair(&rooms, &format!("source-{index}"), now));
    }
    for (sender, _) in pairs.iter().take(16) {
        for first in [1, 9] {
            rooms
                .post(
                    &sender.session.room_id,
                    Role::Sender,
                    sender.credential.expose(),
                    &batch(first, 8, MAX_FRAME_BYTES),
                    now,
                )
                .unwrap();
        }
    }
    let (last, _) = &pairs[16];
    assert_eq!(
        rooms.post(
            &last.session.room_id,
            Role::Sender,
            last.credential.expose(),
            &batch(1, 1, 1),
            now
        ),
        Err(Error::Backpressure)
    );
    let (first, _) = &pairs[0];
    rooms
        .close(
            &first.session.room_id,
            Role::Sender,
            first.credential.expose(),
            now,
        )
        .unwrap();
    rooms
        .post(
            &last.session.room_id,
            Role::Sender,
            last.credential.expose(),
            &batch(1, 1, 1),
            now,
        )
        .unwrap();
}

#[test]
fn unused_invites_idle_peers_and_shutdown_explicitly_remove_the_session() {
    let rooms = Rooms::default();
    let now = Instant::now();
    let first = rooms.create(&"1".repeat(64), "source", now).unwrap();
    assert_eq!(
        rooms
            .join(
                &first.session.room_id,
                &"1".repeat(64),
                "source",
                now + INVITE_TTL
            )
            .err(),
        Some(Error::Expired)
    );
    let (sender, _) = pair(&rooms, "source", now);
    assert_eq!(
        rooms
            .poll(
                &sender.session.room_id,
                Role::Sender,
                sender.credential.expose(),
                0,
                now + IDLE_TTL
            )
            .err(),
        Some(Error::Expired)
    );
    let (sender, _) = pair(&rooms, "source", now);
    rooms.clear();
    assert_eq!(
        rooms
            .poll(
                &sender.session.room_id,
                Role::Sender,
                sender.credential.expose(),
                0,
                now
            )
            .err(),
        Some(Error::Expired)
    );
    assert!(rooms.lock().rates.is_empty());
}

#[test]
fn invitation_rate_and_payload_limits_are_enforced_before_queues_grow() {
    let rooms = Rooms::default();
    let now = Instant::now();
    for _ in 0..30 {
        rooms.create(&"1".repeat(64), "unknown", now).unwrap();
    }
    assert_eq!(
        rooms.create(&"1".repeat(64), "unknown", now).err(),
        Some(Error::RateLimited)
    );
    assert!(
        rooms
            .create(&"1".repeat(64), "unknown", now + RATE_WINDOW)
            .is_ok()
    );
    let (sender, _) = pair(&rooms, "other", now + RATE_WINDOW);
    assert_eq!(
        rooms.post(
            &sender.session.room_id,
            Role::Sender,
            sender.credential.expose(),
            &batch(1, 1, MAX_FRAME_BYTES + 1),
            now + RATE_WINDOW
        ),
        Err(Error::Invalid)
    );
}

#[tokio::test]
async fn join_and_data_wake_registered_long_polls_without_exposing_credentials() {
    let rooms = Rooms::default();
    let now = Instant::now();
    let sender = rooms.create(&"1".repeat(64), "source", now).unwrap();
    let wake = rooms
        .watch(
            &sender.session.room_id,
            Role::Sender,
            sender.credential.expose(),
            now,
        )
        .unwrap();
    let notified = wake.wake.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    let receiver = rooms
        .join(&sender.session.room_id, &"1".repeat(64), "source", now)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), notified)
        .await
        .unwrap();
    let wake = rooms
        .watch(
            &sender.session.room_id,
            Role::Receiver,
            receiver.credential.expose(),
            now,
        )
        .unwrap();
    let notified = wake.wake.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    rooms
        .post(
            &sender.session.room_id,
            Role::Sender,
            sender.credential.expose(),
            &batch(1, 1, 3),
            now,
        )
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), notified)
        .await
        .unwrap();
}

#[test]
fn each_peer_has_one_poll_slot_and_tiny_frames_cannot_grow_the_queue() {
    let rooms = Rooms::default();
    let now = Instant::now();
    let (sender, receiver) = pair(&rooms, "source", now);
    let room = &sender.session.room_id;
    let subscription = rooms
        .watch(room, Role::Sender, sender.credential.expose(), now)
        .unwrap();
    assert_eq!(
        rooms
            .watch(room, Role::Sender, sender.credential.expose(), now)
            .err(),
        Some(Error::Backpressure)
    );
    assert!(
        rooms
            .watch(room, Role::Receiver, receiver.credential.expose(), now)
            .is_ok()
    );
    drop(subscription);
    assert!(
        rooms
            .watch(room, Role::Sender, sender.credential.expose(), now)
            .is_ok()
    );
    for offset in (0..128).step_by(8) {
        rooms
            .post(
                room,
                Role::Sender,
                sender.credential.expose(),
                &batch(offset + 1, 8, 1),
                now,
            )
            .unwrap();
    }
    assert_eq!(
        rooms.post(
            room,
            Role::Sender,
            sender.credential.expose(),
            &batch(129, 1, 1),
            now
        ),
        Err(Error::Backpressure)
    );
}
