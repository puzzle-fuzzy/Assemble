//! 独立原生开发验收；临时服务、会话和代理只存在于本次进程中。
#![cfg_attr(test, allow(clippy::pedantic))]

#[cfg(all(debug_assertions, target_os = "macos"))]
mod probe {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU8, Ordering};

    use assemble_client::{Client, RequestOptions};
    use assemble_desktop_lib::planner_sync_smoke::{SmokeMode, SmokeOptions};
    use assemble_protocol::device::NewDevice;
    use assemble_protocol::primitives::{Platform, Timestamp};
    use assemble_protocol::schedule::{Repeat, ScheduleContent};
    use assemble_server::{SecretString, accounts, devices, http::TestServer, secrets};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::Notify;
    use tokio_util::sync::CancellationToken;

    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    struct Faults {
        mode: AtomicU8,
        changed: Notify,
    }

    impl Faults {
        fn set(&self, mode: SmokeMode) {
            self.mode.store(
                match mode {
                    SmokeMode::Healthy => 0,
                    SmokeMode::Failed => 1,
                    SmokeMode::Held => 2,
                },
                Ordering::SeqCst,
            );
            self.changed.notify_waiters();
        }

        async fn failed(&self) -> bool {
            loop {
                let changed = self.changed.notified();
                match self.mode.load(Ordering::SeqCst) {
                    0 => return false,
                    1 => return true,
                    _ => changed.await,
                }
            }
        }
    }

    async fn forward(
        mut incoming: TcpStream,
        upstream: std::net::SocketAddr,
        faults: Arc<Faults>,
    ) -> std::io::Result<()> {
        let mut header = Vec::new();
        while !header.ends_with(b"\r\n\r\n") {
            if header.len() >= 16 * 1024 {
                return Err(std::io::Error::other("SMOKE_HEADER_LIMIT"));
            }
            header.push(incoming.read_u8().await?);
        }
        if header.starts_with(b"GET /v1/planner HTTP/") && faults.failed().await {
            let body =
                b"{\"error\":{\"code\":\"SMOKE_UNAVAILABLE\",\"message\":\"synthetic failure\"}}";
            incoming.write_all(format!("HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).await?;
            incoming.write_all(body).await?;
            return Ok(());
        }
        // 每个请求都重新经过故障闸门，不能让 HTTP keep-alive 绕过后续模式切换。
        header.truncate(header.len() - 2);
        header.extend_from_slice(b"Connection: close\r\n\r\n");
        let mut destination = TcpStream::connect(upstream).await?;
        destination.write_all(&header).await?;
        tokio::io::copy_bidirectional(&mut incoming, &mut destination).await?;
        Ok(())
    }

    async fn proxy(
        upstream: std::net::SocketAddr,
        stop: CancellationToken,
        faults: Arc<Faults>,
    ) -> Result<(String, tokio::task::JoinHandle<()>)> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let origin = format!("http://{}", listener.local_addr()?);
        let task = tokio::spawn(async move {
            let mut workers = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    () = stop.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break; };
                        let stop = stop.clone();
                        let faults = Arc::clone(&faults);
                        workers.spawn(async move { tokio::select! {
                            () = stop.cancelled() => {},
                            _ = forward(stream, upstream, faults) => {},
                        }});
                    }
                    _ = workers.join_next(), if !workers.is_empty() => {},
                }
            }
            workers.abort_all();
            while workers.join_next().await.is_some() {}
        });
        Ok((origin, task))
    }

    pub fn run() -> Result<()> {
        let frontend = std::env::args()
            .nth(1)
            .ok_or("usage: planner-sync-smoke http://127.0.0.1:<vite-port>")?;
        let directory = tempfile::Builder::new()
            .prefix("assemble-planner-sync-")
            .tempdir()?;
        let runtime = tokio::runtime::Runtime::new()?;
        let stop = CancellationToken::new();
        let faults = Arc::new(Faults {
            mode: AtomicU8::new(1),
            changed: Notify::new(),
        });
        let (mut server, account, device, client, proxy_task) = runtime.block_on(async {
            let server = TestServer::start_default(&directory.path().join("server")).await?;
            let account = accounts::create(
                &server.state.pool,
                "smoke",
                "隔离验收",
                SecretString::new("synthetic-local-only-password"),
            )
            .await?;
            let token = secrets::random_token()?;
            let device = devices::register(
                &server.state.pool,
                &account.id,
                &NewDevice {
                    name: "隔离 Mac".into(),
                    platform: Platform::Macos,
                },
                &secrets::token_digest(token.expose()),
            )
            .await?;
            let device = devices::to_device(device, true);
            let (origin, task) = proxy(server.address, stop.clone(), Arc::clone(&faults)).await?;
            let client = Client::new(assemble_protocol::origin::ServerOrigin::parse(&origin)?)?;
            client.set_bearer(Some(token.clone()));
            let direct = Client::new(server.origin.clone())?;
            direct.set_bearer(Some(token));
            let hold = CancellationToken::new();
            direct
                .create_schedule(
                    &ScheduleContent {
                        title: "隔离同步验收".into(),
                        location: None,
                        start_at: Timestamp::from_millis(Timestamp::now().as_millis() + 3_600_000)
                            .ok_or("SMOKE_TIME")?
                            .into(),
                        end_at: None,
                        repeat: Repeat::None,
                        repeat_until: None,
                        remind_before: None,
                        notes: None,
                    },
                    None,
                    &RequestOptions::new(&hold),
                )
                .await?;
            Ok::<_, Box<dyn std::error::Error>>((server, account.public(), device, client, task))
        })?;
        let control = Arc::clone(&faults);
        let result = assemble_desktop_lib::planner_sync_smoke::run(SmokeOptions {
            client,
            account,
            device,
            directory: directory.path().to_owned(),
            frontend_origin: frontend,
            control: Arc::new(move |mode| control.set(mode)),
        });
        stop.cancel();
        runtime.block_on(async {
            let _ = proxy_task.await;
            server.stop().await;
        });
        let report = result?;
        println!("{}", serde_json::to_string(&report)?);
        if !report.passed {
            return Err("SMOKE_UI_CHECK_FAILED".into());
        }
        Ok(())
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(all(debug_assertions, target_os = "macos"))]
    if let Ok(()) = probe::run() {
        std::process::ExitCode::SUCCESS
    } else {
        eprintln!("PLANNER_SYNC_SMOKE_FAILED");
        std::process::ExitCode::FAILURE
    }
    #[cfg(not(all(debug_assertions, target_os = "macos")))]
    {
        eprintln!("PLANNER_SYNC_SMOKE_REQUIRES_DEBUG_MACOS");
        std::process::ExitCode::FAILURE
    }
}
