//! 独立原生验收入口；所有目录必须为调用方创建的系统临时目录。

fn main() {
    #[cfg(all(debug_assertions, target_os = "macos"))]
    {
        let args: Vec<_> = std::env::args().skip(1).collect();
        if args.len() == 2
            && assemble_desktop_lib::local_sites_smoke::run(&args[0], args[1].clone().into())
                .is_ok()
        {
            return;
        }
    }
    eprintln!("LOCAL_SITES_SMOKE_FAILED");
    std::process::exit(1);
}
