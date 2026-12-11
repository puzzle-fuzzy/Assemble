//! 隔离网页验收：一次性数据库、两秒合成视频与明确放行的本机样本来源。
use std::process::{Command, Stdio};
use std::sync::Arc;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let media = directory.path().join("media");
    std::fs::create_dir_all(&media)?;
    let result = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x90:rate=10",
            "-t",
            "2",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            "libx264",
            "-f",
            "hls",
            "-hls_time",
            "1",
            "-hls_list_size",
            "0",
        ])
        .arg(media.join("sample.m3u8"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !result.success() {
        return Err("sample video creation failed".into());
    }
    let sample_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let sample_origin = format!("http://{}", sample_listener.local_addr()?);
    let samples = axum::Router::new().fallback_service(tower_http::services::ServeDir::new(media));
    let sample_server = tokio::spawn(async move { axum::serve(sample_listener, samples).await });
    let mut config = assemble_server::Config::development(directory.path());
    config.addr = "127.0.0.1:18797".parse()?;
    config.public_origin =
        assemble_protocol::origin::ServerOrigin::parse("http://127.0.0.1:18797")?;
    config.downloads_web_assets_dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../downloads-web/dist");
    let pool = assemble_server::db::open(directory.path()).await?;
    let mut state = assemble_server::http::AppState::new(pool, config);
    state.web_downloads = assemble_download::web::Runtime::for_test_origin(
        directory.path().join("web-downloads"),
        sample_origin.clone(),
    );
    let state = Arc::new(state);
    let listener = tokio::net::TcpListener::bind(state.config.addr).await?;
    println!("preview=http://127.0.0.1:18797/downloads/");
    println!("sample={sample_origin}/sample.m3u8");
    axum::serve(listener, assemble_server::http::router(Arc::clone(&state)))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    state.web_downloads.shutdown().await;
    state.pool.close().await;
    sample_server.abort();
    Ok(())
}
