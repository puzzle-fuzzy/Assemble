//! 真正经过 HTTP 握手验证配对恢复；不采屏、不注入输入，也不使用正式账户。
use super::*;
use assemble_protocol::{
    account::Account,
    device::{Device, NewDevice},
    primitives::Platform,
    remote::RemoteRequest,
};
use assemble_server::{accounts, devices, http::TestServer, secrets};
use assemble_store::secret::{MemorySecretStore, SecretString};
use std::sync::Arc;

struct Silent;
impl crate::state::Notifier for Silent {
    fn received(&self, _: i32, _: &str, _: &str, _: bool) {}
    fn reminder(&self, _: i32, _: &str, _: &str) {}
}

fn shell(
    app: &tauri::AppHandle<tauri::test::MockRuntime>,
    client: Client,
    store: Arc<MemorySecretStore>,
    account: &Account,
    device: &Device,
) -> AppState<tauri::test::MockRuntime> {
    let state = AppState::new(
        app.clone(),
        client,
        Some(store),
        crate::state::Settings::default(),
        "Downloads".into(),
        Arc::new(Silent),
    );
    state.set_session(crate::state::SessionView::SignedIn {
        account: account.into(),
        device: device.into(),
    });
    prepare_identity(&state).unwrap();
    state
}

async fn registered(server: &TestServer, account: &str, name: &str) -> (Device, SecretString) {
    let token = secrets::random_token().unwrap();
    let row = devices::register(
        &server.state.pool,
        account,
        &NewDevice {
            name: name.into(),
            platform: Platform::Windows,
        },
        &secrets::token_digest(token.expose()),
    )
    .await
    .unwrap();
    (devices::to_device(row, true), token)
}

fn client(server: &TestServer, token: &SecretString) -> Client {
    let client = Client::new(server.origin.clone()).unwrap();
    client.set_bearer(Some(token.clone()));
    client
}

async fn connect(
    controller: &AppState<tauri::test::MockRuntime>,
    host: &AppState<tauri::test::MockRuntime>,
) -> RemoteSession {
    let cancel = CancellationToken::new();
    let request = controller
        .client
        .remote_request(
            &RemoteRequest {
                host_id: host.device_id().unwrap(),
            },
            &options(&cancel),
        )
        .await
        .unwrap();
    for _ in 0..4 {
        host.client
            .remote_prepare_host(&request, &options(&cancel))
            .await
            .unwrap();
        let poll = controller
            .client
            .remote_poll(&request.id, 0, 0, &options(&cancel))
            .await
            .unwrap();
        assert_eq!(poll.session.phase, RemotePhase::Pending);
        verify_controller_peer(controller, &poll.session).unwrap();
    }
    assert_eq!(
        controller.client.remote_verification(&request.id),
        host.client.remote_verification(&request.id)
    );
    request
}

#[tokio::test]
// 同一流程需要贯穿重启与控制端换钥匙，保留顺序便于读懂权限边界。
#[allow(clippy::too_many_lines)]
async fn remembered_pair_is_approved_after_restart_but_a_new_controller_key_stays_pending() {
    let directory = tempfile::tempdir().unwrap();
    let mut server = TestServer::start_default(directory.path()).await.unwrap();
    let account = accounts::create(
        &server.state.pool,
        "remote-pair-test",
        "Remote Pair Test",
        SecretString::new("test password for isolated remote approval"),
    )
    .await
    .unwrap()
    .public();
    let (host_device, host_token) = registered(&server, &account.id, "Host").await;
    let (controller_device, controller_token) =
        registered(&server, &account.id, "Controller").await;
    server.state.presence.connect(&account.id, &host_device.id);
    let app = tauri::test::mock_app();
    let store = Arc::new(MemorySecretStore::new());
    let host = shell(
        app.handle(),
        client(&server, &host_token),
        store.clone(),
        &account,
        &host_device,
    );
    let controller = shell(
        app.handle(),
        client(&server, &controller_token),
        store.clone(),
        &account,
        &controller_device,
    );
    let first = connect(&controller, &host).await;
    assert!(!approved(&host, &first));
    let cancel = CancellationToken::new();
    let active = host
        .client
        .remote_accept(&first.id, &options(&cancel))
        .await
        .unwrap();
    remember_host_peer(&host, &active).unwrap();
    let poll = controller
        .client
        .remote_poll(&first.id, 0, 0, &options(&cancel))
        .await
        .unwrap();
    verify_controller_peer(&controller, &poll.session).unwrap();
    controller
        .client
        .remote_end(&first.id, &options(&cancel))
        .await
        .unwrap();
    drop(host);
    drop(controller);

    let host = shell(
        app.handle(),
        client(&server, &host_token),
        store.clone(),
        &account,
        &host_device,
    );
    let controller = shell(
        app.handle(),
        client(&server, &controller_token),
        store,
        &account,
        &controller_device,
    );
    let second = connect(&controller, &host).await;
    assert_ne!(first.id, second.id);
    assert!(approved(&host, &second));
    assert!(
        !approved(&controller, &second),
        "记住被控端身份不授予反向控制权"
    );
    host.client
        .remote_accept(&second.id, &options(&cancel))
        .await
        .unwrap();
    let active = controller
        .client
        .remote_poll(&second.id, 0, 0, &options(&cancel))
        .await
        .unwrap();
    assert_eq!(active.session.phase, RemotePhase::Active);
    verify_controller_peer(&controller, &active.session).unwrap();
    controller
        .client
        .remote_end(&second.id, &options(&cancel))
        .await
        .unwrap();

    controller
        .client
        .set_remote_identity(assemble_remote::crypto::generate_identity().unwrap());
    let changed = connect(&controller, &host).await;
    assert!(!approved(&host, &changed));
    assert_eq!(
        host.client
            .remote_sessions(&options(&cancel))
            .await
            .unwrap()
            .sessions[0]
            .phase,
        RemotePhase::Pending
    );
    controller
        .client
        .remote_end(&changed.id, &options(&cancel))
        .await
        .unwrap();
    server.stop().await;
}
