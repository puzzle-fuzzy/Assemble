use super::*;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn fixture() -> (Vec<u8>, Vec<u8>) {
    let source = tempfile::tempdir().unwrap();
    let payload = vec![73_u8; 32768];
    tokio::fs::write(source.path().join("delayed.bin"), &payload)
        .await
        .unwrap();
    let metadata = librqbit::create_torrent(
        source.path(),
        librqbit::CreateTorrentOptions {
            piece_length: Some(32768),
            ..Default::default()
        },
        &librqbit::spawn_utils::BlockingSpawner::new(1),
    )
    .await
    .unwrap()
    .as_bytes()
    .unwrap();
    (payload, metadata.to_vec())
}

async fn handshake(stream: &mut tokio::net::TcpStream) {
    let mut handshake = [0; 68];
    stream.read_exact(&mut handshake).await.unwrap();
    handshake[20..28].fill(0);
    handshake[48..].copy_from_slice(b"-ASIDLE-123456789012");
    stream.write_all(&handshake).await.unwrap();
    stream.write_all(&[0, 0, 0, 2, 5, 128]).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waits_for_a_choked_peer_beyond_ten_seconds_and_stops_explicitly() {
    let (payload, metadata) = fixture().await;
    let output = tempfile::tempdir().unwrap();
    let (_, files, _) = describe(&metadata).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let wire_payload = payload.clone();
    let seed = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        handshake(&mut stream).await;
        // 对端仍处于 choke，等待上传槽位是正常 BT 行为；旧默认十秒会在解锁前断开。
        tokio::time::sleep(Duration::from_secs(12)).await;
        if stream.write_all(&[0, 0, 0, 1, 1]).await.is_err() {
            return;
        }
        while let Ok(length) = stream.read_u32().await {
            if length == 0 {
                continue;
            }
            assert!(length <= 65536);
            let mut message = vec![0; length as usize];
            if stream.read_exact(&mut message).await.is_err() {
                return;
            }
            if message[0] != 6 {
                continue;
            }
            assert_eq!(length, 13);
            assert_eq!(&message[1..5], &[0; 4]);
            let begin = u32::from_be_bytes(message[5..9].try_into().unwrap()) as usize;
            let size = u32::from_be_bytes(message[9..13].try_into().unwrap()) as usize;
            assert!(begin + size <= wire_payload.len());
            let mut reply = Vec::new();
            reply.extend_from_slice(&(9 + size as u32).to_be_bytes());
            reply.push(7);
            reply.extend_from_slice(&message[1..9]);
            reply.extend_from_slice(&wire_payload[begin..begin + size]);
            if stream.write_all(&reply).await.is_err() {
                return;
            }
        }
    });
    let engine = session(
        output.path().to_owned(),
        CancellationToken::new(),
        &Options {
            local_test: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let handle = engine
        .add_torrent(
            AddTorrent::from_bytes(metadata),
            Some(AddTorrentOptions {
                output_folder: Some(output.path().to_str().unwrap().into()),
                initial_peers: Some(vec![address]),
                overwrite: true,
                ..Default::default()
            }),
        )
        .await
        .unwrap()
        .into_handle()
        .unwrap();
    let completed = tokio::time::timeout(Duration::from_secs(22), async {
        while !handle.stats().finished {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    tokio::time::timeout(Duration::from_secs(2), engine.stop())
        .await
        .unwrap();
    seed.abort();
    let _ = seed.await;
    assert!(completed.is_ok(), "peer was dropped before delayed unchoke");
    assert_eq!(
        tokio::fs::read(output.path().join(&files[0].name))
            .await
            .unwrap(),
        payload
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_an_idle_peer_does_not_wait_for_the_idle_timeout() {
    let (_, metadata) = fixture().await;
    let output = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (ready, connected) = tokio::sync::oneshot::channel();
    let seed = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        handshake(&mut stream).await;
        ready.send(()).unwrap();
        while stream.read_u8().await.is_ok() {}
    });
    let engine = session(
        output.path().to_owned(),
        CancellationToken::new(),
        &Options {
            local_test: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    engine
        .add_torrent(
            AddTorrent::from_bytes(metadata),
            Some(AddTorrentOptions {
                initial_peers: Some(vec![address]),
                overwrite: true,
                ..Default::default()
            }),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), connected)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), engine.stop())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), seed)
        .await
        .unwrap()
        .unwrap();
}
