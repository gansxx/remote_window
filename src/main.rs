#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::sync::Arc;
use remote_window::auth::generate_access_password;
use remote_window::capture::init_dpi_awareness;
use remote_window::host::{HostConfig, HostHandle};
use remote_window::protocol::DEFAULT_PORT;
use remote_window::transport::direct::discover_local_ipv4s;
use remote_window::ui::RemoteDesktopApp;

fn print_help() {
    println!(
        "\
Remote Window - Windows 远程桌面控制工具

用法:
  remote_window.exe                          启动图形界面（控制端 + 被控端合一）
  remote_window.exe --host [选项]            以无界面命令行模式启动被控端共享
  remote_window.exe --help                   显示此帮助信息

选项:
  --port <PORT>        被控端监听端口（默认: {DEFAULT_PORT}）
  --password <PW>      访问密码（未指定时自动生成 6 位随机密码）
"
    );
}

fn load_window_icon() -> egui::IconData {
    let rgba = include_bytes!("../assets/app_icon_64.rgba").to_vec();
    egui::IconData {
        rgba,
        width: 64,
        height: 64,
    }
}

#[cfg(windows)]
fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_help = args.iter().any(|a| a == "--help" || a == "-h");
    let headless_host = args.iter().any(|a| a == "--host");

    #[cfg(windows)]
    if is_help || headless_host {
        attach_parent_console();
    }

    init_dpi_awareness();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    if is_help {
        print_help();
        return Ok(());
    }

    let mut port = DEFAULT_PORT;
    let mut password: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--port" if i + 1 < args.len() => {
                port = args[i + 1].parse()?;
                i += 2;
            }
            "--password" if i + 1 < args.len() => {
                password = Some(args[i + 1].clone());
                i += 2;
            }
            _ => i += 1,
        }
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    if headless_host {
        let pw = password.unwrap_or_else(|| generate_access_password(6));
        let ips = discover_local_ipv4s();
        println!("Remote Window 无界面被控端启动中...");
        println!("局域网地址: {:?} (端口 {port})", ips);
        println!("访问密码: {pw}");
        let host = HostHandle::start(HostConfig::lan(port, pw), rt.handle());
        loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let st = host.status();
            if !st.running {
                if let Some(err) = st.last_error {
                    anyhow::bail!("被控端退出: {err}");
                }
                break;
            }
        }
        return Ok(());
    }

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([840.0, 560.0])
            .with_icon(Arc::new(load_window_icon())),
        ..Default::default()
    };

    eframe::run_native(
        "Remote Window - 远程桌面控制",
        native_options,
        Box::new(|cc| Ok(Box::new(RemoteDesktopApp::new(cc, rt)))),
    )
    .map_err(|e| anyhow::anyhow!("GUI 启动失败: {e}"))?;

    Ok(())
}
