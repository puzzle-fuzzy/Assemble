//! 为浏览器双端验收创建一次性的本机服务；不读取正式环境或建立账户。

use assemble_server::{Config, db, http::TestServer};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::Builder::new()
        .prefix("assemble-quick-preview-")
        .tempdir()?;
    let pool = db::open(directory.path()).await?;
    let mut config = Config::development(directory.path());
    config.quick_web_assets_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../quick-transfer-web/dist");
    // 本机直连验收不需要向外部 STUN 发包；正式配置支持部署者指定的 STUN。
    config.quick_stun_urls.clear();
    let mut server = TestServer::start(config, pool.clone()).await?;
    println!("QUICK_PREVIEW_READY {}", server.origin.as_str());
    let (stop, stopped) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        let _ = stop.send(());
    });
    tokio::select! {
        result = tokio::signal::ctrl_c() => result?,
        _ = stopped => {},
    }
    server.stop().await;
    pool.close().await;
    drop(server);
    directory.close()?;
    Ok(())
}
