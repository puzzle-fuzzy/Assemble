//! 仅调试 macOS 的隔离可见 `WebView` 入口，不调用正式应用 run。

fn main() {
    #[cfg(all(debug_assertions, target_os = "macos"))]
    {
        let arguments: Vec<_> = std::env::args().skip(1).collect();
        if arguments.len() == 3
            && let Ok(report) = assemble_desktop_lib::transfer_metrics_smoke::run(
                &arguments[0],
                &arguments[1],
                arguments[2].clone().into(),
            )
            && let Ok(json) = serde_json::to_string(&report)
        {
            println!("{json}");
            if report.passed {
                return;
            }
        }
    }
    eprintln!("TRANSFER_METRICS_SMOKE_FAILED");
    std::process::exit(1);
}
