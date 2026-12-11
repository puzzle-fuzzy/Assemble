//! 连接任务归监听循环所有，停止不遗留 keep-alive 或未读完的连接。
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use cap_std::fs::Dir;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

pub(crate) fn allowed(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(ip) if ip.is_loopback() || ip.is_private() || ip.is_link_local())
}

pub(crate) fn addresses() -> Vec<Ipv4Addr> {
    let mut addresses = BTreeSet::new();
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            if let IpAddr::V4(ip) = interface.ip()
                && !ip.is_loopback()
                && allowed(IpAddr::V4(ip))
            {
                // 自分配的 link-local 地址只作备用，优先展示常用私网地址。
                addresses.insert((ip.is_link_local(), ip));
            }
        }
    }
    let mut addresses: Vec<_> = addresses.into_iter().map(|(_, ip)| ip).collect();
    addresses.push(Ipv4Addr::LOCALHOST);
    addresses
}

pub(crate) fn urls(addresses: &[Ipv4Addr], port: u16) -> Vec<String> {
    addresses
        .iter()
        .map(|ip| format!("http://{ip}:{port}/"))
        .collect()
}

pub(crate) async fn serve(
    listener: TcpListener,
    root: Arc<Dir>,
    stop: CancellationToken,
    port: u16,
) {
    let app = crate::content::router(root, port);
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            Some(_) = connections.join_next(), if !connections.is_empty() => {},
            incoming = listener.accept() => {
                let Ok((stream, peer)) = incoming else { break };
                if !allowed(peer.ip()) { continue; }
                let service = TowerToHyperService::new(app.clone());
                connections.spawn(async move {
                    let _ = hyper::server::conn::http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(Duration::from_secs(10))
                        .max_buf_size(32 * 1024)
                        .serve_connection(TokioIo::new(stream), service)
                        .await;
                });
            }
        }
    }
    drop(listener);
    connections.abort_all();
    while connections.join_next().await.is_some() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_ipv4_lan_and_loopback_are_admitted() {
        for ip in [
            "127.0.0.1",
            "192.168.1.2",
            "10.0.0.2",
            "172.16.0.2",
            "169.254.1.2",
        ] {
            assert!(allowed(ip.parse().unwrap()));
        }
        for ip in ["8.8.8.8", "100.64.0.1", "172.32.1.1", "::1", "2001:db8::1"] {
            assert!(!allowed(ip.parse().unwrap()));
        }
    }
}
