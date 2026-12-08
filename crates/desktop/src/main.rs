//! 桌面端程序入口：调度图形界面与命令行模式。

#![forbid(unsafe_code)]
// 发布版隐藏控制台窗口，Debug 模式保留控制台便于查看输出
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

/// 安装 panic 钩子：把 panic 的位置（文件:行号）打进日志。
///
/// 默认 hook 只打印 panic 消息，不带位置；而本项目的 `RefCell already
/// borrowed` 报错来自 `RefCell` 的 `borrow_mut()` 冲突，位置信息对定位
/// 哪个视图在嵌套 `update` 里二次借用至关重要，所以这里补一个带位置的 hook。
///
/// 不用 `tracing::error!`：panic 时日志锁可能已被污染，且本 crate 只依赖
/// `tracing-subscriber`（订阅器），不依赖 `tracing` 宏，直接写 stderr 最稳。
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "未知位置".to_string());
        let msg = info.payload().downcast_ref::<&str>().copied();
        let msg = msg.or_else(|| info.payload().downcast_ref::<String>().map(String::as_str));
        eprintln!("[panic] {location}: {}", msg.unwrap_or("未知 panic 消息"));
    }));
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("aria=info,warn")),
        )
        .with_target(false)
        .init();

    install_panic_hook();

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        // 无参数时启动图形界面
        return match aria_ui::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("图形界面启动失败: {error}");
                ExitCode::FAILURE
            }
        };
    }

    // 有参数时执行 CLI 命令行逻辑
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("无法创建运行时: {error}");
            return ExitCode::FAILURE;
        }
    };

    match runtime.block_on(aria_app::cli::run(&args, runtime.handle().clone())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("错误: {error}");
            ExitCode::FAILURE
        }
    }
}
