//! 本机人工验收用的真实 stdio 工具与一次性服务端；只使用合成账户和内存凭据。
#![allow(clippy::pedantic)]

#[path = "../tests/support/mod.rs"]
mod support;

use std::sync::Arc;

use assemble_mcp::server::{self, Assistant};
use assemble_mcp::session::{SessionError, SessionSource, SignedIn};
use assemble_store::secret::MemorySecretStore;

#[derive(Clone)]
struct IsolatedSession(SignedIn);

impl SessionSource for IsolatedSession {
    async fn signed_in(&self) -> Result<SignedIn, SessionError> {
        Ok(self.0.clone())
    }
}

async fn run() -> Result<(), ()> {
    if !cfg!(debug_assertions) {
        return Err(());
    }
    let mut fixture = support::fixture().await;
    let registered = support::register(
        &fixture.server,
        &support::browser(&fixture.server),
        'l',
        "isolated life-review acceptance",
        support::common::USERNAME,
    )
    .await;
    let me = registered.me(&registered.options()).await.map_err(|_| ())?;
    let session = IsolatedSession(SignedIn {
        client: registered.client,
        account: me.account,
        device: me.device,
    });
    let assistant = Assistant::with_download_store(session, Arc::new(MemorySecretStore::new()));
    let outcome = server::serve_on(assistant, tokio::io::stdin(), tokio::io::stdout()).await;
    fixture.server.stop().await;
    outcome.map(|_| ()).map_err(|_| ())
}

#[tokio::main]
async fn main() {
    if run().await.is_err() {
        eprintln!("ISOLATED_LIFE_REVIEW_FAILED");
        std::process::exit(1);
    }
}
