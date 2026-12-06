//! Aria音乐界面层：运行时装配与 GPUI 视图管理
#![deny(unsafe_code)]
#![allow(clippy::wildcard_imports)]

mod bridge;
mod desktop_lyrics;
mod format;
mod http;
pub(crate) mod logo;
mod motion;
pub(crate) mod palette;
mod shell;
mod theme;
mod views;
mod win_accent;

use gpui_kit::*;

use crate::bridge::Backend;

/// 启动图形界面并阻塞至窗口关闭
pub fn run() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let handle = runtime.handle().clone();
    let data_dir = aria_app::cli::default_data_dir();
    // 无界异步通道：UI 线程可以 await 接收，不必轮询
    let (tx, rx) = async_channel::unbounded::<bridge::Msg>();

    // 初始化应用服务并挂载音频引擎
    let backend = runtime.block_on(async {
        let mut kugou = aria_app::Kugou::open(&data_dir, handle.clone())?;
        // 监听音频引擎事件并转发至 UI 消息通道
        let events_tx = tx.clone();
        let events = Box::new(move |event: aria_audio::Event| {
            let msg = match event {
                aria_audio::Event::Ended => bridge::Msg::AudioEnded,
                aria_audio::Event::Failed { message } => bridge::Msg::EngineFailed(message),
                // 引擎事件枚举是 non_exhaustive：将来新增变体时不能漏掉处理
                _ => return,
            };
            let _ = events_tx.try_send(msg);
        });
        let _ = kugou.attach_audio(events)?;
        Ok::<_, aria_app::Error>(Backend::new(kugou, handle.clone(), tx.clone()))
    })?;

    // 记录窗口创建状态
    let opened = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let opened_in_closure = opened.clone();

    let http_client = std::sync::Arc::new(http::AriaHttpClient::new(handle.clone()));

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .with_http_client(http_client)
        .run(move |cx| {
            gpui_kit::init(cx);
            gpui_kit::component::Theme::change(gpui_kit::component::ThemeMode::Dark, None, cx);
            // 深色底上统一把品牌强调色收敛为绿色
            gpui_kit::component::Theme::global_mut(cx).accent = crate::theme::ACCENT_GREEN.into();
            let result = gpui_kit::open_window(window_options(), cx, move |window, cx| {
                let entity = cx.new(|cx| shell::AppShell::new(backend, rx, cx));
                entity.update(cx, |shell, cx| shell.install(window, cx));
                entity
            });
            match result {
                Ok(_) => opened_in_closure.store(true, std::sync::atomic::Ordering::SeqCst),
                Err(error) => tracing::error!(%error, "打开窗口失败"),
            }
        });

    if opened.load(std::sync::atomic::Ordering::SeqCst) {
        Ok(())
    } else {
        Err("打开窗口失败（详见日志）".into())
    }
}

/// 配置主窗口尺寸与属性
fn window_options() -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(120.0), px(80.0)),
            size(px(1180.0), px(780.0)),
        ))),
        window_min_size: Some(size(px(880.0), px(560.0))),
        titlebar: Some(TitlebarOptions {
            title: Some("Aria音乐".into()),
            appears_transparent: true,
            ..Default::default()
        }),
        app_owns_titlebar_drag: true,
        // 桌面环境应用标识
        app_id: Some("aria".to_owned()),
        // 逐像素透明（桌面/其它窗口直接透出），模糊层在首帧后由 win_accent 叠加
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    }
}
