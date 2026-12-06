//! 应用主外壳：导航、内容承载、播放调度、播放队列抽屉与桌面歌词窗口

use std::sync::Arc;
use std::time::Duration;

use async_channel::Receiver;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use aria_api::model::{Page, Song};
use aria_store::DesktopLyricSettings;

use crate::bridge::{Backend, Msg, Nav};
use crate::desktop_lyrics::{DesktopLyrics, DesktopLyricsView};
use crate::theme::{
    ACCENT_GREEN, ACCENT_GREEN_HOVER, ACCENT_GREEN_LIGHT, CANVAS_BG, CARD_BG, CARD_BORDER, SURFACE_HOVER, TEXT_FAINT,
    TEXT_MUTED, TEXT_PRIMARY, badge, cover_box, friendly_error_message, hex_rgb, main_card, notice, notice_with_icon,
    quality_badge, rgba, song_cover,
};
use crate::views::discover::DiscoverView;
use crate::views::favorites::FavoritesView;
use crate::views::login::LoginView;
use crate::views::now_playing::NowPlayingView;
use crate::views::player::{PlayMode, PlayerBar, PlayerModel, mode_label};
use crate::views::preferences::PreferencesView;
use crate::views::search::SearchView;

/// 检查连续自动跳过次数是否未超限
fn should_skip_unplayable(skips: usize) -> bool {
    skips < MAX_AUTO_SKIPS
}

/// 轻提示默认展示时长（保持紧凑克制）
const TOAST_TTL: Duration = Duration::from_millis(2600);

/// 自动续播允许连续跳过的曲目上限（避免死循环）
const MAX_AUTO_SKIPS: usize = 5;

/// 歌曲行三点菜单（点击行尾「···」时弹出）
pub(crate) struct RowMenu {
    /// 待操作的歌曲
    song: Song,
    /// 歌曲所在歌单（`Some` 时菜单提供「从歌单移除」）
    listid: Option<String>,
    /// 弹出锚点（窗口坐标）
    position: Point<Pixels>,
}

/// 缓存的子视图实体集合
struct Views {
    player_bar: Entity<PlayerBar>,
    favorites: Entity<FavoritesView>,
    discover: Entity<DiscoverView>,
    now_playing: Entity<NowPlayingView>,
    login: Entity<LoginView>,
    preferences: Entity<PreferencesView>,
    search: Entity<SearchView>,
}

/// 应用主外壳状态
pub(crate) struct AppShell {
    backend: Backend,
    pub(crate) nav: Nav,
    logged_in: bool,
    /// 账号昵称（登录态变化时读一次，渲染期直接复用）
    nickname: Option<String>,
    /// 真实用户头像地址（启动后异步拉取，取不到时回退为占位图标）
    avatar: Option<SharedString>,
    player: Entity<PlayerModel>,
    views: Option<Views>,
    toast: Option<SharedString>,
    /// 是否展开右侧播放队列抽屉
    show_queue: bool,
    /// 是否展开右侧偏好设置抽屉
    show_preferences: bool,
    /// 顶栏搜索输入框（安装时创建）
    top_search: Option<Entity<InputState>>,
    /// 搜索框事件订阅
    top_search_sub: Option<Subscription>,
    /// 搜索框是否持有焦点（持有焦点时空格交给输入框）
    top_search_focused: bool,
    /// 桌面歌词共享状态（浮窗与设置面板都读它）
    pub(crate) desktop_lyrics: Option<Entity<DesktopLyrics>>,
    /// 桌面歌词浮窗句柄（关闭后可能变成失效句柄，用 update 探测）
    desktop_window: Option<WindowHandle<DesktopLyricsView>>,
    /// 桌面歌词浮窗的位置（逻辑像素）：切走/切回重建窗口时保持原位置
    lyrics_pos: Option<(f32, f32)>,
    /// 主窗口关闭订阅：桌面歌词是独立窗口，必须让进程跟着主窗口退出
    window_close_sub: Option<Subscription>,
    /// 主窗口激活状态订阅：切到别的软件时才显示桌面歌词
    window_activation_sub: Option<Subscription>,
    /// 主窗口当前是否在前台
    main_window_active: bool,
    /// 导航切换序号
    pub(crate) nav_seq: u64,
    /// 轻提示变更序号（驱动浮动提示下落动效）
    toast_seq: u64,
    /// 播放队列抽屉切换序号（驱动抽屉滑入动效）
    queue_seq: u64,
    /// 歌词请求序列号（用于丢弃过期响应）
    lyrics_seq: u64,
    /// 播放请求序列号（用于丢弃过期的取址结果）
    play_seq: u64,
    /// 连续自动跳过的曲目计数
    auto_skips: usize,
    /// 轻提示过期计时任务（重复提示时自动取消前一个）
    toast_task: Option<Task<()>>,
    personal_fm_mark: Option<String>,
    is_personal_fm_active: bool,
    is_fetching_personal_fm: bool,
    /// 电台首批数据尚未返回（区分首启与后台预取）
    is_starting_personal_fm: bool,
    /// 队列已播完，等待下一批数据自动续播
    awaiting_personal_fm: bool,
    /// 「添加到歌单」浮层：待添加的歌曲（None 表示未打开）
    add_to: Option<Vec<Song>>,
    /// 歌曲行三点菜单（None 表示未打开）
    row_menu: Option<RowMenu>,
    /// 切音质重播时应保持暂停（切音质不改变当前播放状态）
    replay_paused: bool,
    /// 进入红心漫游前的播放模式（退出后恢复）
    fm_mode_backup: Option<PlayMode>,
    /// 播放模型变更订阅（队列抽屉的当前曲目标记靠它才能跟上切歌）
    player_sub: Option<Subscription>,
    /// 上一次渲染时看到的当前曲目哈希与队列长度（只在真正切歌/换队列时重绘外壳）
    shown_track: Option<String>,
    shown_queue_len: usize,
    _drain: Task<()>,
}

/// 用户头像占位（未取到真实头像或加载失败时的降级样式）
fn avatar_placeholder(logged_in: bool) -> AnyElement {
    div()
        .w(px(24.0))
        .h(px(24.0))
        .flex_shrink_0()
        .rounded_full()
        .bg(if logged_in {
            ACCENT_GREEN_LIGHT
        } else {
            SURFACE_HOVER
        })
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(IconName::User)
                .size(px(13.0))
                .text_color(if logged_in { ACCENT_GREEN } else { TEXT_MUTED }),
        )
        .into_any_element()
}

/// 读取当前账号昵称（只在登录态变化时调用，渲染期不得碰数据库）
fn read_nickname(app: &aria_app::Kugou) -> Option<String> {
    app.store()
        .account()
        .ok()
        .flatten()
        .map(|account| account.nickname)
        .filter(|nickname| !nickname.is_empty())
}

impl AppShell {
    /// 创建主外壳状态
    pub(crate) fn new(backend: Backend, receiver: Receiver<Msg>, cx: &mut Context<Self>) -> Self {
        let logged_in = backend.app().is_logged_in();
        let has_engine = backend.has_engine();
        // 恢复持久化的播放模式与音量设置
        let mode = backend.app().play_mode();
        let volume = backend.app().volume();
        let muted = backend.app().is_muted();
        let quality = backend
            .app()
            .settings()
            .map_or_else(|_| "flac".to_owned(), |settings| settings.quality);
        let initial_volume = if muted { 0.0 } else { volume };
        let player = cx.new(|_| PlayerModel::new(has_engine, mode, initial_volume, quality));
        // 事件驱动收取后台消息：通道为空时任务挂起，不占用 CPU，
        // 也不需要用固定间隔去轮询。
        let drain = cx.spawn(async move |this, cx| {
            while let Ok(msg) = receiver.recv().await {
                if this.update(cx, |shell, cx| shell.apply(msg, cx)).is_err() {
                    return;
                }
            }
        });
        let nickname = read_nickname(&backend.app());
        // 桌面歌词的样式与开关从配置文件恢复；浮窗本身在 install 里按需打开
        let lyric_settings = backend
            .app()
            .settings()
            .map_or_else(|_| DesktopLyricSettings::default(), |settings| settings.desktop_lyrics);
        let desktop_lyrics = cx.new(|_| DesktopLyrics::new(&lyric_settings));
        let lyrics_pos = match (lyric_settings.pos_x, lyric_settings.pos_y) {
            (Some(x), Some(y)) => Some((x, y)),
            _ => None,
        };
        Self {
            backend,
            nav: if logged_in { Nav::Discover } else { Nav::Login },
            logged_in,
            nickname,
            avatar: None,
            player,
            views: None,
            toast: None,
            show_queue: false,
            show_preferences: false,
            top_search: None,
            top_search_sub: None,
            top_search_focused: false,
            desktop_lyrics: Some(desktop_lyrics),
            desktop_window: None,
            lyrics_pos,
            window_close_sub: None,
            window_activation_sub: None,
            main_window_active: true,
            nav_seq: 1,
            toast_seq: 1,
            queue_seq: 1,
            lyrics_seq: 0,
            play_seq: 0,
            auto_skips: 0,
            toast_task: None,
            personal_fm_mark: None,
            is_personal_fm_active: false,
            is_fetching_personal_fm: false,
            is_starting_personal_fm: false,
            awaiting_personal_fm: false,
            add_to: None,
            row_menu: None,
            replay_paused: false,
            fm_mode_backup: None,
            player_sub: None,
            shown_track: None,
            shown_queue_len: 0,
            _drain: drain,
        }
    }

    /// 初始化并挂载各子视图
    pub(crate) fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.views.is_some() {
            return;
        }
        let shell = cx.entity().downgrade();
        let backend = self.backend.clone();
        let player = self.player.clone();
        let desktop_lyrics = self
            .desktop_lyrics
            .clone()
            .unwrap_or_else(|| cx.new(|_| DesktopLyrics::new(&DesktopLyricSettings::default())));

        let player_bar = cx.new(|cx| PlayerBar::new(backend.clone(), shell.clone(), player.clone(), window, cx));
        let favorites = cx.new(|cx| FavoritesView::new(backend.clone(), shell.clone(), player.clone(), cx));
        let discover = cx.new(|cx| DiscoverView::new(backend.clone(), shell.clone(), player.clone(), cx));
        let now_playing = cx.new(|cx| NowPlayingView::new(backend.clone(), player.clone(), cx));
        let login = cx.new(|cx| LoginView::new(backend.clone(), window, cx));
        let search = cx.new(|cx| SearchView::new(backend.clone(), shell.clone(), player.clone(), cx));
        let top_search = cx.new(|cx| InputState::new(window, cx).placeholder("搜索音乐…"));
        // 回车提交查询；聚焦状态用于让空格键归属输入框而不是全局播放控制
        self.top_search_sub = Some(cx.subscribe(&top_search, |this, _state, event: &InputEvent, cx| match event {
            InputEvent::PressEnter { .. } => this.submit_search(cx),
            InputEvent::Focus => {
                this.top_search_focused = true;
            }
            InputEvent::Blur => {
                this.top_search_focused = false;
            }
            _ => {}
        }));
        self.top_search = Some(top_search.clone());
        let preferences = cx.new(|cx| {
            PreferencesView::new(
                backend,
                shell.clone(),
                player.clone(),
                desktop_lyrics.clone(),
                window,
                cx,
            )
        });

        // 队列抽屉在本视图内渲染：不订阅播放模型的话，切歌后它的当前曲目高亮会停在上一首。
        // 只在真正切歌或队列长度变化时重绘，不跟着 180ms 一次的播放进度徒劳重绘。
        self.player_sub = Some(cx.observe(&self.player, |this, player, cx| {
            let (track, len) = {
                let model = player.read(cx);
                (model.current_hash().map(str::to_owned), model.queue.len())
            };
            if track != this.shown_track || len != this.shown_queue_len {
                this.shown_track = track;
                this.shown_queue_len = len;
                cx.notify();
            }
        }));

        // 主窗口关闭时必须结束进程：桌面歌词是独立置顶窗口，
        // 否则关掉主界面后进程会继续挂在后台，只剩一个歌词浮窗。
        let main_window = window.window_handle().window_id();
        self.window_close_sub = Some(cx.on_window_closed(move |cx, closed| {
            if closed == main_window {
                cx.quit();
            }
        }));

        self.desktop_lyrics = Some(desktop_lyrics.clone());
        self.views = Some(Views {
            player_bar,
            favorites: favorites.clone(),
            discover,
            now_playing,
            login,
            preferences,
            search,
        });
        self.ensure_loaded(cx);
        favorites.update(cx, FavoritesView::ensure);
        // 桌面上显示歌词的时机与主窗口焦点挂钩：等首帧渲染完成、窗口真正激活后再订阅，
        // 避免建窗期「先是未激活 → 弹出歌词 → 立刻激活 → 收起」的闪烁
        let shell = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            // 根视图默认会铺一层不透明的主题底色，窗口因此完全看不到背后；
            // 把根视图底色清成透明，背景完全交给 shell 自己的半透明画布
            if let Some(Some(root)) = window.root::<gpui_kit::base::Root>() {
                root.update(cx, |root, _| {
                    root.style().background = Some(hsla(0.0, 0.0, 0.0, 0.0).into());
                });
            }
            // 首帧后再换成系统亚克力材质：建窗期的 accent 设置会覆盖它
            crate::win_accent::enable_acrylic(window);
            shell
                .update(cx, |shell, cx| shell.watch_main_window_activation(window, cx))
                .ok();
        });
        // 启动即拉取一次真实头像（昵称与头像以服务端为准）
        self.request_profile();
    }

    /// 拉取登录用户资料（昵称与真实头像）
    fn request_profile(&self) {
        if !self.logged_in {
            return;
        }
        let app = self.backend.app();
        self.backend
            .spawn(async move { Msg::Profile(app.profile().await.map_err(|error| error.to_string())) });
    }

    /// 分发处理后台异步事件
    fn apply(&mut self, msg: Msg, cx: &mut Context<Self>) {
        let (favorites, discover, login, now_playing, search) = {
            let Some(views) = self.views.as_ref() else {
                return;
            };
            (
                views.favorites.clone(),
                views.discover.clone(),
                views.login.clone(),
                views.now_playing.clone(),
                views.search.clone(),
            )
        };

        match msg {
            Msg::AuthCode(result) => login.update(cx, |view, cx| view.on_auth_code(result, cx)),
            Msg::Login(result) => {
                let ok = result.is_ok();
                login.update(cx, |view, cx| view.on_login(result, cx));
                if ok {
                    self.on_logged_in(cx);
                }
            }
            Msg::Playlists(result) => favorites.update(cx, |view, cx| view.on_playlists(result, cx)),
            Msg::Tracks(seq, result) => favorites.update(cx, |view, cx| view.on_tracks(seq, result, cx)),
            Msg::Daily(result) => discover.update(cx, |view, cx| view.on_daily(result, cx)),
            Msg::Search(seq, result) => search.update(cx, |view, cx| view.on_search(seq, result, cx)),
            Msg::PersonalFm(result) => self.on_personal_fm(result, cx),
            Msg::Lyrics(seq, result) => {
                // 忽略过期请求的歌词响应
                if seq == self.lyrics_seq {
                    // 桌面歌词与播放页共用同一份歌词：只请求一次，两处同时更新
                    if let Some(desktop) = self.desktop_lyrics.clone() {
                        let title = self.player.read(cx).current_labels().1;
                        desktop.update(cx, |state, cx| state.set_lyrics(title, result.clone(), cx));
                    }
                    now_playing.update(cx, |view, cx| view.set_lines(result, cx));
                }
            }
            Msg::TrackRemoved(result) => match result {
                Ok(()) => {
                    favorites.update(cx, FavoritesView::refresh_current);
                }
                Err(error) => {
                    tracing::warn!(%error, "移除歌曲失败");
                    self.set_toast(friendly_error_message(&error), cx);
                }
            },
            Msg::Liked(result) => self.on_liked(result, cx),
            Msg::AddedToPlaylist(result) => self.on_added_to_playlist(result, cx),
            // 歌曲真实最高音质的批量结果：写入共享播放模型，各列表自行重渲染
            Msg::Qualities(list) => {
                self.player.update(cx, |model, model_cx| {
                    model.apply_qualities(list);
                    model_cx.notify();
                });
            }
            // 播放请求：过期的响应必须丢弃，否则旧歌会抢在新歌之前起播
            Msg::PlayReady {
                seq,
                hash,
                track,
                preview_ms,
                resume_ms,
            } => {
                if seq != self.play_seq {
                    return;
                }
                // 曲目必须仍是当前曲目才起播
                let is_current = self
                    .player
                    .read(cx)
                    .current_song()
                    .is_some_and(|song| song.hash == hash);
                if !is_current {
                    return;
                }
                if let Some(engine) = self.backend.engine() {
                    // 切音质：带着当前进度起播，而不是从 0 重来
                    if resume_ms > 0 {
                        engine.play_at(track, resume_ms);
                    } else {
                        engine.play(track);
                    }
                    // 起播必然进入播放态：暂停中切音质要把暂停状态还原回去
                    if std::mem::take(&mut self.replay_paused) {
                        engine.toggle();
                    }
                }
                // 上游仅授权试听片段
                if preview_ms > 0 {
                    self.set_toast(format!("仅试听 {} 秒（完整版需会员或购买）", preview_ms / 1000), cx);
                }
            }
            Msg::PlayFailed { seq, hash, message } => {
                if seq != self.play_seq {
                    return;
                }
                self.replay_paused = false;
                self.on_play_failed(&hash, &message, cx);
            }
            Msg::AudioEnded => {
                // 正常播放结束，重置连续跳过计数
                self.auto_skips = 0;
                self.play_next(cx);
            }
            // 播放失败处理：提示并尝试跳过
            Msg::EngineFailed(message) => self.on_engine_failed(&message, cx),
            // 当前登录用户资料（昵称与真实头像）
            Msg::Profile(result) => match result {
                Ok(profile) => {
                    if !profile.nickname.is_empty() {
                        self.nickname = Some(profile.nickname);
                    }
                    self.avatar = Some(SharedString::from(profile.avatar)).filter(|url| !url.is_empty());
                    cx.notify();
                }
                Err(error) => tracing::warn!(%error, "获取用户资料失败"),
            },
            Msg::Noop => {}
            Msg::Toast(text) => self.set_toast(text, cx),
            Msg::LoggedOut => self.on_logged_out(cx),
            // 每日签到结果：已签到与到账都走同一条提示
            Msg::CheckIn(result) => match result {
                Ok(outcome) if outcome.already => self.set_toast("今日已签到，明天再来".to_owned(), cx),
                Ok(outcome) => self.set_toast(
                    format!("签到成功，到账 {} 小时畅听时长", outcome.hours),
                    cx,
                ),
                Err(error) => self.set_toast(format!("签到失败: {error}"), cx),
            },
            Msg::RemoveTracks { listid, fileids } => self.remove_tracks(&listid, &fileids),
        }
    }

    /// 顶栏搜索提交：切到搜索页并执行查询
    fn submit_search(&mut self, cx: &mut Context<Self>) {
        let Some(input) = self.top_search.clone() else {
            return;
        };
        let keyword = input.read(cx).value().to_string();
        let keyword = keyword.trim().to_owned();
        if keyword.is_empty() {
            return;
        }
        let Some(search) = self.views.as_ref().map(|views| views.search.clone()) else {
            return;
        };
        self.set_nav(Nav::Search, cx);
        search.update(cx, |view, cx| view.execute_search(keyword, cx));
    }

    /// 切换导航页面
    pub(crate) fn set_nav(&mut self, nav: Nav, cx: &mut Context<Self>) {
        if self.nav != nav {
            self.nav = nav;
            self.nav_seq += 1;
            self.ensure_loaded(cx);
            cx.notify();
        }
    }

    /// 打开偏好设置抽屉
    pub(crate) fn open_preferences(&mut self, cx: &mut Context<Self>) {
        if !self.show_preferences {
            self.show_preferences = true;
            cx.notify();
        }
    }

    /// 关闭偏好设置抽屉
    pub(crate) fn close_preferences(&mut self, cx: &mut Context<Self>) {
        if self.show_preferences {
            self.show_preferences = false;
            cx.notify();
        }
    }

    /// 切换桌面歌词（主界面按钮与设置面板都走这里）
    pub(crate) fn toggle_desktop_lyrics(&mut self, cx: &mut Context<Self>) {
        let enabled = self.desktop_lyrics.as_ref().is_some_and(|state| state.read(cx).enabled);
        self.set_desktop_lyrics(!enabled, cx);
    }

    /// 设置桌面歌词开关：更新状态、持久化，并按需创建 / 关闭浮窗
    pub(crate) fn set_desktop_lyrics(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let Some(state) = self.desktop_lyrics.clone() else {
            return;
        };
        state.update(cx, |state, cx| state.set_enabled(enabled, cx));

        let app = self.backend.app();
        self.backend.spawn(async move {
            match app.update_settings(|settings| settings.desktop_lyrics.enabled = enabled) {
                Ok(()) => Msg::Noop,
                Err(error) => Msg::Toast(format!("保存桌面歌词开关失败: {error}")),
            }
        });

        if enabled {
            // 正在使用 Aria 时不显示桌面歌词，切到别的软件后由焦点回调弹出
            if !self.main_window_active {
                self.open_desktop_lyrics(cx);
            }
        } else {
            self.close_desktop_lyrics(cx);
        }
        cx.notify();
    }

    /// 订阅主窗口焦点变化（首帧渲染后注册，保证拿到的初始状态是准确的）
    fn watch_main_window_activation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.main_window_active = window.is_window_active();
        self.window_activation_sub = Some(cx.observe_window_activation(window, |shell, window, cx| {
            shell.on_main_window_activation(window.is_window_active(), cx);
        }));
    }

    /// 主窗口获得焦点 → 收起歌词浮窗；失去焦点（用户切到别的软件）→ 放出歌词浮窗
    fn on_main_window_activation(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.main_window_active == active {
            return;
        }
        self.main_window_active = active;
        let enabled = self
            .desktop_lyrics
            .as_ref()
            .is_some_and(|state| state.read(cx).enabled);
        if !enabled {
            return;
        }
        if active {
            self.close_desktop_lyrics(cx);
        } else {
            self.open_desktop_lyrics(cx);
        }
    }

    /// 创建（或复用）桌面歌词浮窗
    fn open_desktop_lyrics(&mut self, cx: &mut Context<Self>) {
        // 句柄可能已经失效（用户在浮窗里点过关闭）：用一次空更新探测
        if let Some(handle) = self.desktop_window.as_ref() {
            if handle.update(cx, |_, _, _| ()).is_ok() {
                return;
            }
            self.desktop_window = None;
        }
        // 建窗延到本次更新结束之后：按钮回调里直接建窗会嵌套窗口更新
        let shell = cx.entity().downgrade();
        cx.defer(move |cx| {
            shell
                .update(cx, |shell, cx| shell.create_desktop_lyrics_window(cx))
                .ok();
        });
    }

    /// 真正创建桌面歌词窗口（已存在则什么都不做）
    fn create_desktop_lyrics_window(&mut self, cx: &mut Context<Self>) {
        if self.desktop_window.is_some() {
            return;
        }
        let Some(state) = self.desktop_lyrics.clone() else {
            return;
        };
        let player = self.player.clone();
        // 窗口尺寸按字号算，建出来的透明区域才不会比文字大出一大块
        let style = state.read(cx).style;
        let restore_pos = self.lyrics_pos;
        let options = crate::desktop_lyrics::window_options(cx, restore_pos, style);
        match cx.open_window(options, move |_window, cx| {
            cx.new(|cx| DesktopLyricsView::new(player, state, restore_pos, cx))
        }) {
            Ok(handle) => self.desktop_window = Some(handle),
            Err(error) => {
                tracing::warn!(%error, "打开桌面歌词窗口失败");
                self.set_toast("桌面歌词窗口打开失败，请稍后重试".to_owned(), cx);
            }
        }
    }

    /// 关闭桌面歌词浮窗（不动开关状态），并记住用户拖到的位置
    fn close_desktop_lyrics(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.desktop_window.take() else {
            return;
        };
        // 窗口可能已被用户关掉：失效句柄的更新会返回错误，忽略即可
        if let Ok(bounds) = handle.update(cx, |_, window, _| {
            // 原生拖动后 GPUI 缓存的位置可能落后；直接问 Win32 更可靠
            crate::win_accent::window_origin(window).unwrap_or_else(|| {
                let origin = window.bounds().origin;
                (f32::from(origin.x), f32::from(origin.y))
            })
        }) {
            self.remember_lyrics_pos(bounds);
        }
        handle.update(cx, |_, window, _| window.remove_window()).ok();
    }

    /// 记录浮窗位置并写盘：下次显示（含重启后）还原到同一位置
    fn remember_lyrics_pos(&mut self, pos: (f32, f32)) {
        self.lyrics_pos = Some(pos);
        let (x, y) = pos;
        let app = self.backend.app();
        self.backend.spawn(async move {
            let _ = app.update_settings(|settings| {
                settings.desktop_lyrics.pos_x = Some(x);
                settings.desktop_lyrics.pos_y = Some(y);
            });
            Msg::Noop
        });
    }

    /// 切换播放队列抽屉展开状态
    pub(crate) fn toggle_queue(&mut self, cx: &mut Context<Self>) {
        self.show_queue = !self.show_queue;
        if self.show_queue {
            self.queue_seq += 1;
        }
        cx.notify();
    }

    /// 激活视图时触发数据加载
    fn ensure_loaded(&mut self, cx: &mut Context<Self>) {
        let Some(views) = self.views.as_ref() else {
            return;
        };
        match self.nav {
            Nav::Favorites => views.favorites.update(cx, FavoritesView::ensure),
            Nav::Discover => views.discover.update(cx, DiscoverView::ensure),
            Nav::Search | Nav::NowPlaying | Nav::Login => {}
        }
    }

    /// 重新加载当前页面的数据
    #[allow(dead_code)]
    pub(crate) fn reload_current(&mut self, cx: &mut Context<Self>) {
        let Some(views) = self.views.as_ref() else {
            return;
        };
        match self.nav {
            Nav::Favorites => views.favorites.update(cx, FavoritesView::reload),
            Nav::Discover => views.discover.update(cx, DiscoverView::reload),
            Nav::Search | Nav::NowPlaying | Nav::Login => {}
        }
    }

    /// 设置播放队列并播放指定索引歌曲
    pub(crate) fn play_queue(&mut self, songs: Arc<Vec<Song>>, index: usize, cx: &mut Context<Self>) {
        if index >= songs.len() {
            return;
        }
        // 换成普通队列就意味着退出红心漫游：恢复记忆的播放模式
        self.leave_radio(cx);
        self.auto_skips = 0;
        self.request_qualities(&songs, cx);
        self.player.update(cx, |model, model_cx| {
            model.set_queue(songs, index);
            model_cx.notify();
        });
        self.play_index(cx);
        self.load_lyrics(cx);
    }

    /// 退出红心漫游并恢复进入前的播放模式
    fn leave_radio(&mut self, cx: &mut Context<Self>) {
        let was_radio = self.is_personal_fm_active || self.player.read(cx).radio;
        self.is_personal_fm_active = false;
        self.is_starting_personal_fm = false;
        self.awaiting_personal_fm = false;
        if !was_radio {
            return;
        }
        let mode = self.fm_mode_backup.take().unwrap_or(PlayMode::ListLoop);
        self.player.update(cx, |model, model_cx| {
            model.radio = false;
            model.mode = mode;
            model_cx.notify();
        });
    }

    /// 在现有队列内跳转播放
    ///
    /// 队列不变，所以不退出红心电台（否则随手点一首队列里的歌
    /// 就会把无限流变成有限队列，配上列表循环就是“几首歌来回转”）。
    pub(crate) fn play_current_index(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.player.read(cx).queue.len() {
            return;
        }
        self.auto_skips = 0;
        self.awaiting_personal_fm = false;
        self.player.update(cx, |model, model_cx| {
            model.set_index(index);
            model_cx.notify();
        });
        self.play_index(cx);
        self.load_lyrics(cx);
        self.check_fm_prefetch(cx);
    }

    /// 用最新音质重新取址并播放当前曲目（切音质后从当前进度继续，不回到开头）
    pub(crate) fn replay_current(&mut self, cx: &mut Context<Self>) {
        let (resume_ms, paused) = {
            let model = self.player.read(cx);
            if model.current_song().is_none() {
                return;
            }
            // 暂停中切音质：重新取址后仍保持暂停，不自己接着播
            (
                model.snapshot.position_ms,
                model.snapshot.state == aria_audio::State::Paused,
            )
        };
        self.replay_paused = paused;
        self.play_index_at(resume_ms, cx);
    }

    /// 播放当前选中歌曲
    fn play_index(&mut self, cx: &mut Context<Self>) {
        self.replay_paused = false;
        self.play_index_at(0, cx);
    }

    /// 从指定进度开始播放当前选中的曲目
    fn play_index_at(&mut self, resume_ms: u64, cx: &mut Context<Self>) {
        let Some(song) = self.player.read(cx).current_song().cloned() else {
            return;
        };
        let app = self.backend.app();
        // 全局音质偏好以播放模型为准（设置页与播放条切换后立即生效）
        let quality = self.player.read(cx).quality.clone();
        // 携带歌曲哈希与请求序号：过期的取址结果必须被丢弃，
        // 否则先发后到的旧请求会抢在新歌之前起播。
        let hash = song.hash.clone();
        self.play_seq += 1;
        let seq = self.play_seq;
        self.backend.spawn(async move {
            match app.prepare_play(&song, &quality).await {
                Ok((track, playback)) => Msg::PlayReady {
                    seq,
                    hash,
                    track,
                    preview_ms: playback.preview_ms,
                    // 试听片段的时长更短，定位点不能超前于片段结尾
                    resume_ms: if playback.preview_ms > 0 {
                        resume_ms.min(playback.preview_ms.saturating_sub(1_000))
                    } else {
                        resume_ms
                    },
                },
                Err(error) => Msg::PlayFailed {
                    seq,
                    hash,
                    message: error.to_string(),
                },
            }
        });
    }

    /// 处理取址失败（忽略过期响应，提示并尝试跳过）
    fn on_play_failed(&mut self, hash: &str, message: &str, cx: &mut Context<Self>) {
        // 忽略非当前曲目的失败响应
        let is_current = self
            .player
            .read(cx)
            .current_song()
            .is_some_and(|song| song.hash == hash);
        if !is_current {
            return;
        }
        tracing::warn!(%hash, %message, "曲目取址播放失败");
        if should_skip_unplayable(self.auto_skips) {
            // 静默跳过下一首，避免连续自动跳歌时反复弹出 Toast 打扰用户
            self.skip_unplayable(cx);
        } else {
            self.set_toast(format!("播放失败: {}", friendly_error_message(message)), cx);
        }
    }

    /// 处理音频引擎拉流或解码失败事件
    fn on_engine_failed(&mut self, message: &str, cx: &mut Context<Self>) {
        tracing::warn!(%message, "音频引擎解码失败");
        if should_skip_unplayable(self.auto_skips) {
            self.skip_unplayable(cx);
        } else {
            self.set_toast(format!("播放失败: {}", friendly_error_message(message)), cx);
        }
    }

    /// 当前曲目不可播时尝试跳过至下一首
    fn skip_unplayable(&mut self, cx: &mut Context<Self>) {
        if !should_skip_unplayable(self.auto_skips) {
            tracing::warn!(skips = self.auto_skips, "连续跳过过多，停止自动跳过");
            return;
        }
        self.auto_skips += 1;
        self.play_next(cx);
    }

    /// 播放下一首歌曲（遵循当前播放模式；红心电台强制顺序）
    pub(crate) fn play_next(&mut self, cx: &mut Context<Self>) {
        let next_idx = if self.is_personal_fm_active {
            // 电台是无限流：播放模式对它无效，只按顺序前进且不回绕队首
            self.player.read(cx).sequential_next()
        } else {
            self.player.read(cx).next_index()
        };
        if let Some(idx) = next_idx {
            self.player.update(cx, |model, model_cx| {
                model.set_index(idx);
                model_cx.notify();
            });
            self.play_index(cx);
            self.load_lyrics(cx);
            self.check_fm_prefetch(cx);
        } else if self.is_personal_fm_active {
            // 队尾：拉下一批，数据到位后由 on_personal_fm 自动续播
            self.awaiting_personal_fm = true;
            self.prefetch_personal_fm(cx);
        }
    }

    /// 开启红心 Radio（无限流漫游电台）
    pub(crate) fn start_personal_fm(&mut self, cx: &mut Context<Self>) {
        // 每次都从干净的一页开始，避免上一轮残留的队列把 remain/index 算错
        self.is_personal_fm_active = true;
        self.is_starting_personal_fm = true;
        self.awaiting_personal_fm = false;
        self.personal_fm_mark = None;
        // 漫游是无限流：播放模式固定为列表循环，并记住原模式供退出时恢复。
        // 已在漫游中再次点击时不能用当前（被锁定的）模式覆盖备份。
        let remembered = self.player.read(cx).mode;
        self.fm_mode_backup.get_or_insert(remembered);
        self.player.update(cx, |model, model_cx| {
            model.radio = true;
            model.mode = PlayMode::ListLoop;
            model_cx.notify();
        });
        self.prefetch_personal_fm(cx);
    }

    /// 拉取红心电台歌曲
    ///
    /// 首启不带当前曲目；续拉带上本地队列最后一首与剩余首数，
    /// 上游靠这两个字段才能接着往下推荐。
    fn prefetch_personal_fm(&mut self, cx: &mut Context<Self>) {
        if self.is_fetching_personal_fm {
            return;
        }
        self.is_fetching_personal_fm = true;
        let (previous, remain) = if self.is_starting_personal_fm {
            (None, 0)
        } else {
            let player = self.player.read(cx);
            let remain = player.queue.len().saturating_sub(player.index + 1);
            (player.queue.last().cloned(), remain as u32)
        };
        let mark = self.personal_fm_mark.clone();
        let app = self.backend.app();
        self.backend.spawn(async move {
            Msg::PersonalFm(
                app.personal_fm(previous.as_ref(), remain, mark.as_deref())
                    .await
                    .map_err(|e| e.to_string()),
            )
        });
    }

    /// 处理红心电台返回数据
    fn on_personal_fm(&mut self, result: Result<Page<Song>, String>, cx: &mut Context<Self>) {
        self.is_fetching_personal_fm = false;
        match result {
            Ok(page) => {
                self.personal_fm_mark = page.cursor;
                let songs = page.items;
                if self.is_starting_personal_fm {
                    self.is_starting_personal_fm = false;
                    if songs.is_empty() {
                        self.leave_radio(cx);
                        if self.player.read(cx).queue.is_empty() {
                            self.set_toast("未获取到推荐电台歌曲，请稍后重试".to_owned(), cx);
                        }
                        return;
                    }
                    self.auto_skips = 0;
                    self.request_qualities(&songs, cx);
                    self.player.update(cx, |model, model_cx| {
                        model.set_queue(Arc::new(songs), 0);
                        model_cx.notify();
                    });
                    self.play_index(cx);
                    self.load_lyrics(cx);
                    self.check_fm_prefetch(cx);
                    return;
                }
                // 用户已切到别的队列：丢弃迟到的预取结果，别污染当前播放
                if !self.is_personal_fm_active {
                    return;
                }
                let first_new = self.player.update(cx, |player, model_cx| {
                    let first = player.append_songs(songs.clone());
                    model_cx.notify();
                    first
                });
                self.request_qualities(&songs, cx);
                // 队尾空窗期拿到新歌：立即续播，而不是停在原地等下一次切歌
                if self.awaiting_personal_fm {
                    if let Some(idx) = first_new {
                        self.awaiting_personal_fm = false;
                        self.player.update(cx, |model, model_cx| {
                            model.set_index(idx);
                            model_cx.notify();
                        });
                        self.play_index(cx);
                        self.load_lyrics(cx);
                        self.check_fm_prefetch(cx);
                    } else {
                        // 整页都是队里已有的歌：不装作在播，给个明确提示
                        self.awaiting_personal_fm = false;
                        self.set_toast("红心电台暂时没有新歌，请稍后重试".to_owned(), cx);
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "获取红心电台失败");
                if self.is_starting_personal_fm {
                    self.leave_radio(cx);
                }
                self.set_toast(friendly_error_message(&error), cx);
            }
        }
    }

    /// 检查是否需要静默预取下一批红心电台歌曲
    fn check_fm_prefetch(&mut self, cx: &mut Context<Self>) {
        if !self.is_personal_fm_active || self.is_starting_personal_fm || self.is_fetching_personal_fm {
            return;
        }
        let player = self.player.read(cx);
        let current = player.index;
        let total = player.queue.len();
        // 当距离队尾还剩 2 首或更少时，在后台静默拉取下一批
        if total.saturating_sub(current) <= 2 {
            self.prefetch_personal_fm(cx);
        }
    }

    /// 切换主播放/暂停（响应全局 Space 快捷键）
    pub(crate) fn toggle_play(&mut self, cx: &mut Context<Self>) {
        if let Some(engine) = self.backend.engine() {
            engine.toggle();
            cx.notify();
        }
    }

    /// 播放上一首歌曲（遵循当前播放模式；红心电台强制顺序）
    pub(crate) fn play_prev(&mut self, cx: &mut Context<Self>) {
        self.auto_skips = 0;
        self.awaiting_personal_fm = false;
        let prev_idx = if self.is_personal_fm_active {
            self.player.read(cx).sequential_prev()
        } else {
            self.player.read(cx).prev_index()
        };
        if let Some(idx) = prev_idx {
            self.player.update(cx, |model, model_cx| {
                model.set_index(idx);
                model_cx.notify();
            });
            self.play_index(cx);
            self.load_lyrics(cx);
        }
    }

    /// 异步加载当前歌曲歌词
    fn load_lyrics(&mut self, cx: &mut Context<Self>) {
        let Some(song) = self.player.read(cx).current_song().cloned() else {
            return;
        };
        self.lyrics_seq += 1;
        let seq = self.lyrics_seq;
        let app = self.backend.app();
        self.backend
            .spawn(async move { Msg::Lyrics(seq, app.lyrics(&song).await.map_err(|error| error.to_string())) });
    }

    /// 从歌单中批量移除歌曲
    fn remove_tracks(&mut self, listid: &str, fileids: &[i64]) {
        if fileids.is_empty() {
            return;
        }
        let app = self.backend.app();
        let listid = listid.to_owned();
        let fileids = fileids.to_vec();
        self.backend.spawn(async move {
            Msg::TrackRemoved(app.remove(&listid, &fileids).await.map_err(|error| error.to_string()))
        });
    }

    /// 处理收藏到「我喜欢」的结果
    fn on_liked(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                self.set_toast("已添加到「我喜欢」".to_owned(), cx);
                if let Some(views) = self.views.as_ref() {
                    // 封面区显示的是曲目数，收藏后必须刷新侧栏与详情
                    views.favorites.update(cx, FavoritesView::reload);
                    // 正在看「我喜欢」时，曲目列表也必须立刻重拉，否则收藏像是没生效
                    views.favorites.update(cx, FavoritesView::refresh_current);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "收藏歌曲失败");
                self.set_toast(format!("收藏失败: {}", friendly_error_message(&error)), cx);
            }
        }
    }

    /// 处理添加到指定歌单的结果
    fn on_added_to_playlist(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                self.set_toast("已添加到歌单".to_owned(), cx);
                if let Some(views) = self.views.as_ref() {
                    views.favorites.update(cx, FavoritesView::reload);
                    views.favorites.update(cx, FavoritesView::refresh_current);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "添加到歌单失败");
                self.set_toast(format!("添加失败: {}", friendly_error_message(&error)), cx);
            }
        }
    }

    /// 打开「添加到歌单」浮层
    pub(crate) fn open_add_to(&mut self, songs: Vec<Song>, cx: &mut Context<Self>) {
        if songs.is_empty() {
            return;
        }
        self.add_to = Some(songs);
        cx.notify();
    }

    /// 在鼠标位置展开歌曲行的三点菜单
    pub(crate) fn open_row_menu(
        &mut self,
        song: Song,
        listid: Option<String>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = Some(RowMenu { song, listid, position });
        cx.notify();
    }

    /// 收起歌曲行三点菜单
    fn close_row_menu(&mut self, cx: &mut Context<Self>) {
        if self.row_menu.take().is_some() {
            cx.notify();
        }
    }

    /// 批量查询歌曲真实最高音质（已查询过的 hash 不重复请求）
    pub(crate) fn request_qualities(&mut self, songs: &[Song], cx: &mut Context<Self>) {
        crate::views::tracks::request_qualities(&self.player, &self.backend, songs, cx);
    }

    /// 处理登录成功事件
    fn on_logged_in(&mut self, cx: &mut Context<Self>) {
        self.logged_in = true;
        self.nickname = read_nickname(&self.backend.app());
        self.avatar = None;
        self.request_profile();
        if let Some(views) = self.views.as_ref() {
            views.login.update(cx, LoginView::reset);
            views.favorites.update(cx, FavoritesView::reload);
            views.discover.update(cx, DiscoverView::reload);
        }
        self.show_preferences = false;
        // 必须走 set_nav：否则历史栈与当前页不同步，后退/前进会失效
        self.set_nav(Nav::Discover, cx);
        cx.notify();
    }

    /// 处理退出登录事件
    fn on_logged_out(&mut self, cx: &mut Context<Self>) {
        self.logged_in = false;
        self.nickname = None;
        self.avatar = None;
        // 清空旧账号的界面状态
        if let Some(views) = self.views.as_ref() {
            views.favorites.update(cx, FavoritesView::reset);
            views.discover.update(cx, DiscoverView::reset);
            views.now_playing.update(cx, NowPlayingView::clear);
        }
        // 歌词属于账号数据：退出时一并关掉浮窗，避免桌面上留着上一账号的歌词
        self.set_desktop_lyrics(false, cx);
        if let Some(state) = self.desktop_lyrics.clone() {
            state.update(cx, DesktopLyrics::clear);
        }
        self.show_preferences = false;
        self.set_nav(Nav::Login, cx);
    }

    /// 展示全局轻提示
    fn set_toast(&mut self, text: String, cx: &mut Context<Self>) {
        self.toast_seq += 1;
        self.toast = Some(SharedString::from(text));
        cx.notify();
        // 到期后再收一次提示：一次性计时任务，重复提示时会自动取消上一个
        self.toast_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_TTL).await;
            let _ = this.update(cx, |shell, cx| {
                shell.toast = None;
                shell.toast_task = None;
                cx.notify();
            });
        }));
    }

    /// 手动关闭全局轻提示弹窗
    pub(crate) fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        if self.toast.is_some() {
            self.toast = None;
            self.toast_task = None;
            cx.notify();
        }
    }

    /// 渲染主内容区顶栏（含沉浸式窗口拖拽与 Windows 11 风格窗口控制按钮）
    fn top_header(&self, window: &mut Window, cx: &Context<Self>) -> impl IntoElement {
        let is_maximized = window.is_maximized();

        // 不能把整条顶栏标记为拖拽区：窗口控件的命中区会覆盖子元素，
        // 标题栏区域一旦被标成 HTCAPTION，里面的按钮就永远收不到点击。
        // 可拖拽范围只保留中间的空白填充块（见下方 flex_1 占位）。
        let mut header = h_flex()
            .w_full()
            .h(px(48.0))
            .pl_4()
            .items_center()
            .border_b_1()
            .border_color(CARD_BORDER);

        // 顶栏全局搜索：回车后进入搜索页并展示单曲结果
        if let Some(input) = self.top_search.as_ref() {
            header = header.child(
                h_flex()
                    .id("top_search_box")
                    .w(px(260.0))
                    .ml_2()
                    .px_3()
                    .py(px(4.0))
                    .rounded(px(10.0))
                    .bg(CARD_BG)
                    .border_1()
                    .border_color(CARD_BORDER)
                    .gap(px(8.0))
                    .items_center()
                    .child(Icon::new(IconName::Search).size(px(14.0)).text_color(TEXT_MUTED))
                    .child(div().flex_1().min_w(px(0.0)).child(Input::new(input).appearance(false).w_full())),
            );
        }

        header
            // 窗口可拖动中间区域（原生支持双击缩放/最大化）
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .window_control_area(WindowControlArea::Drag),
            )
            // Windows 11 原生贴合无边框窗口控制按钮
            .child(
                h_flex()
                    .h_full()
                    .items_center()
                    .ml_1()
                    // 最小化
                    .child(
                        div()
                            .id("win_min")
                            .w(px(44.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(TEXT_MUTED)
                            .hover(|s| s.bg(SURFACE_HOVER).text_color(TEXT_PRIMARY))
                            .window_control_area(WindowControlArea::Min)
                            .on_click(|_event, window, _cx| {
                                window.minimize_window();
                            })
                            .child(Icon::new(IconName::WindowMinimize).size(px(12.0))),
                    )
                    // 最大化 / 还原
                    .child(
                        div()
                            .id("win_max")
                            .w(px(44.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(TEXT_MUTED)
                            .hover(|s| s.bg(SURFACE_HOVER).text_color(TEXT_PRIMARY))
                            .window_control_area(WindowControlArea::Max)
                            .on_click(|_event, window, _cx| {
                                window.zoom_window();
                            })
                            .child(
                                Icon::new(if is_maximized {
                                    IconName::WindowRestore
                                } else {
                                    IconName::WindowMaximize
                                })
                                .size(px(12.0)),
                            ),
                    )
                    // 关闭
                    .child(
                        div()
                            .id("win_close")
                            .w(px(44.0))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(TEXT_MUTED)
                            .hover(|s| s.bg(hex_rgb(0xe81123)).text_color(rgb(0xffffff)))
                            .window_control_area(WindowControlArea::Close)
                            .on_click(|_event, window, _cx| {
                                window.remove_window();
                            })
                            .child(Icon::new(IconName::WindowClose).size(px(12.0))),
                    ),
            )
    }

    /// 渲染左侧导航侧边栏
    #[allow(clippy::too_many_lines)]
    fn sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut column = v_flex().id("sidebar").w(px(204.0)).h_full().p_2().gap(px(8.0));

        // 两大主模块：发现 / 收藏
        let nav_items = [
            (Nav::Discover, IconName::Compass, "发现"),
            (Nav::Favorites, IconName::Heart, "收藏"),
        ];

        let mut nav_column = v_flex().w_full().gap(px(2.0));
        for (idx, (nav, icon, label)) in nav_items.into_iter().enumerate() {
            let active = self.nav == nav;
            let btn = div()
                .id(("side_nav", idx))
                .role(Role::Button)
                .cursor_pointer()
                .w_full()
                .h(px(32.0))
                .px_2()
                .rounded(px(6.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .when(active, |this| {
                    this.bg(CARD_BG)
                        .text_color(TEXT_PRIMARY)
                        .font_weight(FontWeight::BOLD)
                        .shadow_xs()
                })
                .when(!active, |this| {
                    this.text_color(TEXT_MUTED)
                        .hover(|s| s.bg(SURFACE_HOVER).text_color(TEXT_PRIMARY))
                })
                .on_click(cx.listener(move |shell, _event, _window, cx| shell.set_nav(nav, cx)))
                .child(
                    Icon::new(icon)
                        .size(px(15.0))
                        .text_color(if active { ACCENT_GREEN } else { TEXT_MUTED }),
                )
                .child(div().text_xs().child(label));

            nav_column = nav_column.child(btn);
        }
        column = column.child(nav_column);

        // 侧边栏只保留导航与底部账号入口，中段用弹性空白撑开
        column = column.child(div().flex_1());

        // 底部用户胶囊与入口（固定于侧边栏底部）
        let username = self.nickname.clone().unwrap_or_else(|| {
            if self.logged_in {
                "已登录".to_owned()
            } else {
                "点击登录".to_owned()
            }
        });

        let avatar_element = match self.avatar.clone() {
            Some(url) => {
                let logged_in = self.logged_in;
                img(url)
                    .w(px(24.0))
                    .h(px(24.0))
                    .flex_shrink_0()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover)
                    .with_fallback(move || avatar_placeholder(logged_in))
                    .into_any_element()
            }
            None => avatar_placeholder(self.logged_in),
        };

        let user_capsule = div()
            .id("sidebar_user_capsule")
            .role(Role::Button)
            .cursor_pointer()
            .flex_1()
            .min_w(px(0.0))
            .h(px(32.0))
            .flex()
            .items_center()
            .px_2()
            .rounded(px(6.0))
            .hover(|s| s.bg(SURFACE_HOVER))
            .on_click(cx.listener(|shell, _event, _window, cx| {
                if shell.logged_in {
                    shell.open_preferences(cx);
                } else {
                    shell.set_nav(Nav::Login, cx);
                }
            }))
            .child(
                h_flex()
                    .w_full()
                    .gap(px(8.0))
                    .items_center()
                    .child(avatar_element)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(TEXT_PRIMARY)
                            .truncate()
                            .child(username),
                    ),
            );

        let preferences_btn = div()
            .id("sidebar_preferences_btn")
            .role(Role::Button)
            .cursor_pointer()
            .w(px(32.0))
            .h(px(32.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .when(self.show_preferences, |s| s.bg(CARD_BG).shadow_xs())
            .when(!self.show_preferences, |s| s.hover(|h| h.bg(SURFACE_HOVER)))
            .on_click(cx.listener(|shell, _event, _window, cx| shell.open_preferences(cx)))
            .child(
                Icon::new(IconName::Settings)
                    .size(px(15.0))
                    .text_color(if self.show_preferences {
                        ACCENT_GREEN
                    } else {
                        TEXT_MUTED
                    }),
            );

        let bottom_bar = h_flex()
            .w_full()
            .pt_2()
            .border_t_1()
            .border_color(CARD_BORDER)
            .items_center()
            .justify_between()
            .gap(px(4.0))
            .child(user_capsule)
            .child(preferences_btn);

        column = column.child(bottom_bar);
        column
    }

    /// 渲染顶部浮动提示弹窗（遵循设计系统 Level 1 质感，具备语义化图标与轻量关闭交互）
    fn toast_element(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let text = self.toast.clone()?;
        let toast_id = ("top_toast_entrance", self.toast_seq);
        let shell = cx.entity().downgrade();

        let is_error = text.contains("失败")
            || text.contains("错误")
            || text.contains("未能")
            || text.contains("异常")
            || text.contains("不稳定")
            || text.contains("超时");

        let is_success = text.contains("成功")
            || text.contains("已加入")
            || text.contains("已收藏")
            || text.contains("已保存")
            || text.contains("已清除")
            || text.contains("已从");

        let (icon_name, icon_col, icon_bg) = if is_error {
            (IconName::CircleAlert, hex_rgb(0xef4444), rgba(0xef4444, 0.16))
        } else if is_success {
            (IconName::Check, ACCENT_GREEN, ACCENT_GREEN_LIGHT)
        } else {
            (IconName::Sparkles, ACCENT_GREEN, ACCENT_GREEN_LIGHT)
        };

        let content = h_flex()
            .items_center()
            .gap(px(8.0))
            .pl(px(10.0))
            .pr(px(8.0))
            .py(px(6.0))
            .max_w(px(520.0))
            .rounded(px(999.0))
            .bg(CARD_BG)
            .border_1()
            .border_color(CARD_BORDER)
            .shadow_lg()
            // 语义化状态图标指示器（带柔和圆形背景色）
            .child(
                div()
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded_full()
                    .bg(icon_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(icon_name).size(px(13.0)).text_color(icon_col)),
            )
            // 提示文案内容
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(TEXT_PRIMARY)
                    .truncate()
                    .child(text),
            )
            // 快速手动关闭按钮
            .child(
                div()
                    .id("toast_close_btn")
                    .role(Role::Button)
                    .cursor_pointer()
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(TEXT_FAINT)
                    .hover(|s| s.bg(SURFACE_HOVER).text_color(TEXT_PRIMARY))
                    .on_click(move |_event, _window, cx| {
                        shell.update(cx, AppShell::dismiss_toast).ok();
                    })
                    .child(Icon::new(IconName::X).size(px(11.0))),
            );

        Some(
            crate::motion::toast_entrance(
                div()
                    .absolute()
                    .top(px(14.0))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(content),
                toast_id,
            )
            .into_any_element(),
        )
    }

    /// 渲染歌曲行三点菜单（点击行尾「···」后在鼠标位置展开）
    fn row_menu_overlay(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let menu = self.row_menu.as_ref()?;
        let viewport = window.viewport_size();
        // 从点击点向左下方展开，并夹在窗口内，避免菜单溢出被裁掉
        let width = 156.0_f32;
        let height = if menu.listid.is_some() { 76.0 } else { 44.0 };
        let x = f32::from(menu.position.x);
        let y = f32::from(menu.position.y);
        let screen_width = f32::from(viewport.width);
        let screen_height = f32::from(viewport.height);
        let left = (x - width).clamp(8.0, (screen_width - width - 8.0).max(8.0));
        let top = (y + 6.0).clamp(8.0, (screen_height - height - 8.0).max(8.0));

        let song = menu.song.clone();
        let listid = menu.listid.clone();
        let backend = self.backend.clone();
        let fileid = song.fileid;

        let mut items = v_flex().w_full().gap(px(1.0));
        items = items.child(
            div()
                .id("row_menu_add")
                .role(Role::Button)
                .cursor_pointer()
                .w_full()
                .h(px(30.0))
                .px_2()
                .gap(px(8.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .text_xs()
                .text_color(TEXT_PRIMARY)
                .hover(|s| s.bg(SURFACE_HOVER))
                .on_click(cx.listener(move |shell, _event, _window, cx| {
                    shell.row_menu = None;
                    shell.open_add_to(vec![song.clone()], cx);
                }))
                .child(Icon::new(IconName::ListPlus).size(px(13.0)).text_color(TEXT_MUTED))
                .child("添加到歌单"),
        );
        if let Some(listid) = listid {
            items = items.child(
                div()
                    .id("row_menu_remove")
                    .role(Role::Button)
                    .cursor_pointer()
                    .w_full()
                    .h(px(30.0))
                    .px_2()
                    .gap(px(8.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(TEXT_PRIMARY)
                    .hover(|s| s.bg(SURFACE_HOVER))
                    .on_click(cx.listener(move |shell, _event, _window, cx| {
                        shell.close_row_menu(cx);
                        if fileid != 0 {
                            backend.send(Msg::RemoveTracks {
                                listid: listid.clone(),
                                fileids: vec![fileid],
                            });
                        } else {
                            backend.send(Msg::Toast("这首歌缺少可移除的内部 ID".to_owned()));
                        }
                    }))
                    .child(Icon::new(IconName::Trash).size(px(13.0)).text_color(TEXT_MUTED))
                    .child("从歌单移除"),
            );
        }

        Some(
            div()
                .id("row_menu_backdrop")
                .absolute()
                .inset_0()
                .on_click(cx.listener(|shell, _event, _window, cx| shell.close_row_menu(cx)))
                .child(
                    v_flex()
                        .id("row_menu_panel")
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .p_1()
                        .rounded(px(8.0))
                        .bg(CARD_BG)
                        .border_1()
                        .border_color(CARD_BORDER)
                        .shadow_lg()
                        // 菜单项的点击不能冒泡到背景，否则点下去会先把自己关掉
                        .on_mouse_down(MouseButton::Left, |_event, _window, cx| cx.stop_propagation())
                        .child(items),
                )
                .into_any_element(),
        )
    }

    /// 渲染「添加到歌单」浮层
    fn add_to_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let songs = self.add_to.as_ref()?;
        let views = self.views.as_ref()?;
        let playlists = views.favorites.read(cx).playlists.clone();
        let shell = cx.entity().downgrade();
        let backend = self.backend.clone();

        let summary = if songs.len() == 1 {
            SharedString::from(
                songs
                    .first()
                    .map_or_else(String::new, |song| song.display_title().to_owned()),
            )
        } else {
            SharedString::from(format!("{} 首歌曲", songs.len()))
        };

        let mut list = v_flex()
            .id("add_to_scroll")
            .max_h(px(320.0))
            .overflow_y_scrollbar()
            .gap(px(2.0));
        for (idx, playlist) in playlists.iter().filter(|p| p.is_liked() || p.kind != 1).enumerate() {
            let listid = playlist.listid.clone();
            let name = SharedString::from(playlist.name.as_str());
            let count = SharedString::from(playlist.count.to_string());
            let liked = playlist.is_liked();
            let songs_for_click = songs.clone();
            let shell_for_click = shell.clone();
            let backend_for_click = backend.clone();
            list = list.child(
                h_flex()
                    .id(("add_to_item", idx))
                    .role(Role::Button)
                    .w_full()
                    .px_2()
                    .py_2()
                    .rounded(px(7.0))
                    .gap(px(10.0))
                    .items_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(SURFACE_HOVER))
                    .on_click(move |_event, _window, cx| {
                        shell_for_click
                            .update(cx, |shell, cx| {
                                shell.add_to = None;
                                cx.notify();
                            })
                            .ok();
                        let app = backend_for_click.app();
                        let songs = songs_for_click.clone();
                        let listid = listid.clone();
                        backend_for_click.spawn(async move {
                            Msg::AddedToPlaylist(
                                app.add_to_playlist(&listid, &songs)
                                    .await
                                    .map_err(|error| error.to_string()),
                            )
                        });
                    })
                    .child(if liked {
                        div()
                            .w(px(30.0))
                            .h(px(30.0))
                            .flex_shrink_0()
                            .rounded(px(6.0))
                            .bg(rgba(0xef4444, 0.14))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(IconName::Heart).size(px(14.0)).text_color(hex_rgb(0xef4444)))
                            .into_any_element()
                    } else {
                        cover_box(&name, 30.0)
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.0))
                            .text_xs()
                            .text_color(TEXT_PRIMARY)
                            .truncate()
                            .child(name),
                    )
                    .child(div().text_size(px(10.5)).text_color(TEXT_FAINT).child(count)),
            );
        }
        // 歌单还没拉回来时给一句明确提示，别让浮层看起来像空的、点不动
        if playlists.is_empty() {
            list = list.child(notice_with_icon(
                IconName::ListMusic,
                "歌单列表还没加载完成，请稍后再试",
            ));
        }

        let card = v_flex()
            .w(px(380.0))
            .max_h(px(440.0))
            .p_4()
            .gap(px(10.0))
            .rounded(px(12.0))
            .bg(CARD_BG)
            .border_1()
            .border_color(CARD_BORDER)
            .shadow_lg()
            // 卡片内的点击不能穿透到背景遮罩（否则点歌单会直接把浮层关掉）
            .on_mouse_down(MouseButton::Left, |_event, _window, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(TEXT_PRIMARY)
                                    .child("添加到歌单"),
                            )
                            .child(div().text_xs().text_color(TEXT_MUTED).child(summary)),
                    )
                    .child({
                        let shell = shell.clone();
                        Button::new("add_to_close")
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .tooltip("取消")
                            .on_click(move |_event, _window, cx| {
                                shell
                                    .update(cx, |shell, cx| {
                                        shell.add_to = None;
                                        cx.notify();
                                    })
                                    .ok();
                            })
                    }),
            )
            .child(list);

        Some(
            div()
                .id("add_to_backdrop")
                .absolute()
                .inset_0()
                .bg(hsla(0.0, 0.0, 0.0, 0.28))
                .flex()
                .items_center()
                .justify_center()
                .on_click(move |_event, _window, cx| {
                    shell
                        .update(cx, |shell, cx| {
                            shell.add_to = None;
                            cx.notify();
                        })
                        .ok();
                })
                .child(card)
                .into_any_element(),
        )
    }

    /// 渲染右侧播放队列抽屉
    fn queue_drawer(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.show_queue {
            return None;
        }

        let (queue, rows, current_idx, is_playing, mode, qualities) = {
            let model = self.player.read(cx);
            (
                model.queue.clone(),
                model.rows.clone(),
                model.index,
                model.snapshot.state == aria_audio::State::Playing,
                model.mode,
                model.qualities.clone(),
            )
        };

        let mut panel = main_card()
            .w(px(320.0))
            .h_full()
            .p_3()
            .gap(px(8.0))
            .flex()
            .flex_col()
            .shadow_lg();

        // 队列标题与控制按钮
        let header = h_flex()
            .w_full()
            .pb_2()
            .border_b_1()
            .border_color(CARD_BORDER)
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .child(Icon::new(IconName::ListMusic).size(px(18.0)).text_color(ACCENT_GREEN))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::BOLD)
                            .text_color(TEXT_PRIMARY)
                            .child("播放队列"),
                    )
                    .child(badge(
                        format!("{} 首", queue.len()),
                        ACCENT_GREEN_LIGHT,
                        ACCENT_GREEN_HOVER,
                    )),
            )
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .child(badge(
                        if self.is_personal_fm_active {
                            "红心电台 · 顺序"
                        } else {
                            mode_label(mode)
                        },
                        CANVAS_BG,
                        TEXT_MUTED,
                    ))
                    .child(
                        Button::new("close_queue")
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .tooltip("收起队列")
                            .on_click(cx.listener(|shell, _event, _window, cx| shell.toggle_queue(cx))),
                    ),
            );

        panel = panel.child(header);

        if queue.is_empty() {
            panel = panel.child(notice_with_icon(IconName::ListMusic, "队列暂无歌曲"));
        } else {
            let mut list = v_flex()
                .id("queue_tracks_scroll")
                .flex_1()
                .min_h(px(0.0))
                .overflow_y_scrollbar()
                .gap(px(4.0));
            for idx in 0..queue.len() {
                let is_current = idx == current_idx;
                let shell = cx.entity().downgrade();
                // 展示文本已在队列入队时预格式化：渲染期不再拼字符串
                let row = rows.get(idx);
                let quality = queue
                    .get(idx)
                    .and_then(|song| qualities.get(&song.hash).copied())
                    .unwrap_or_default();

                list = list.child(
                    h_flex()
                        .id(("q_track", idx))
                        .role(Role::Button)
                        .w_full()
                        .px_2()
                        .py_2()
                        .rounded(px(6.0))
                        .gap(px(8.0))
                        .items_center()
                        .cursor_pointer()
                        .when(is_current, |this| this.bg(SURFACE_HOVER))
                        .when(!is_current, |this| this.hover(|s| s.bg(SURFACE_HOVER)))
                        .on_click(move |_event, _window, cx| {
                            shell.update(cx, |shell, cx| shell.play_current_index(idx, cx)).ok();
                        })
                        .child(
                            div()
                                .w(px(20.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(is_current, |this| {
                                    if is_playing {
                                        this.child(crate::motion::pulsating_icon(
                                            Icon::new(IconName::AudioLines).size(px(14.0)).text_color(ACCENT_GREEN),
                                            ("q_track_wave", idx),
                                        ))
                                    } else {
                                        this.child(Icon::new(IconName::Music).size(px(14.0)).text_color(ACCENT_GREEN))
                                    }
                                })
                                .when(!is_current, |this| {
                                    this.child(
                                        div()
                                            .text_xs()
                                            .text_color(TEXT_FAINT)
                                            .child(crate::format::index_label(idx)),
                                    )
                                }),
                        )
                        .child(song_cover(
                            row.map_or("", |r| r.cover.as_ref()),
                            row.map_or("", |r| r.title.as_ref()),
                            28.0,
                        ))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(0.0))
                                .gap(px(1.0))
                                .child(
                                    h_flex()
                                        .gap(px(5.0))
                                        .items_center()
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .text_xs()
                                                .font_weight(if is_current {
                                                    FontWeight::BOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(TEXT_PRIMARY)
                                                .truncate()
                                                .child(row.map_or_else(
                                                    || SharedString::new_static(""),
                                                    |row| row.title.clone(),
                                                )),
                                        )
                                        .child(quality_badge(quality)),
                                )
                                .child(
                                    div().text_xs().text_color(TEXT_MUTED).truncate().child(
                                        row.map_or_else(|| SharedString::new_static(""), |row| row.singer.clone()),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(TEXT_FAINT)
                                .child(row.map_or_else(|| SharedString::new_static(""), |row| row.duration.clone())),
                        ),
                );
            }
            panel = panel.child(list);
        }

        Some(crate::motion::drawer_entrance(panel, ("queue_drawer_panel", self.queue_seq)).into_any_element())
    }

    /// 右侧偏好抽屉（含半透明遮罩，点击遮罩即关闭）
    fn preferences_overlay(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.show_preferences {
            return None;
        }
        let preferences = self.views.as_ref()?.preferences.clone();
        Some(
            div()
                .id("preferences_backdrop")
                .absolute()
                .inset_0()
                .bg(hsla(220.0 / 360.0, 0.2, 0.08, 0.32))
                .on_click(cx.listener(|shell, _event, _window, cx| shell.close_preferences(cx)))
                .child(
                    h_flex()
                        .id("preferences_panel")
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .occlude()
                        // 点在面板上不能把抽屉关掉：遮罩的点击只对空白处生效
                        .on_mouse_down(MouseButton::Left, |_event, _window, cx| cx.stop_propagation())
                        .child(preferences),
                )
                .into_any_element(),
        )
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(views) = self.views.as_ref() else {
            return notice("初始化中…");
        };

        let body = match self.nav {
            Nav::Discover => views.discover.clone().into_any_element(),
            Nav::NowPlaying => views.now_playing.clone().into_any_element(),
            Nav::Favorites => views.favorites.clone().into_any_element(),
            Nav::Search => views.search.clone().into_any_element(),
            Nav::Login => views.login.clone().into_any_element(),
        };

        // 根容器填满窗口视口
        v_flex()
            .relative()
            .size_full()
            .bg(CANVAS_BG)
            .text_color(TEXT_PRIMARY)
            .overflow_hidden()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _window, cx| {
                // 偏好抽屉里可能正在输入色值，顶栏搜索框也可能正持有焦点：空格都交给输入框
                if !this.show_preferences && !this.top_search_focused && event.keystroke.key == "space" {
                    this.toggle_play(cx);
                }
            }))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(0.0))
                    .p(px(8.0))
                    .gap(px(8.0))
                    .child(self.sidebar(cx))
                    .child(
                        main_card()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.0))
                            .h_full()
                            .overflow_hidden()
                            .child(self.top_header(window, cx))
                            .child(div().flex_1().min_h(px(0.0)).child(crate::motion::page_entrance(
                                div().relative().size_full().child(body),
                                ("main_route_page", self.nav_seq),
                            ))),
                    )
                    .children(self.queue_drawer(cx))
                    .children(self.add_to_overlay(cx)),
            )
            .child(views.player_bar.clone())
            .children(self.toast_element(cx))
            // 菜单用窗口坐标定位，必须挂在窗口根节点下
            .children(self.row_menu_overlay(window, cx))
            .children(self.preferences_overlay(cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::pedantic)]

    // 避免与 gpui_kit::* 宏冲突
    use super::{MAX_AUTO_SKIPS, should_skip_unplayable};

    #[test]
    fn auto_skip_stops_after_the_cap() {
        assert!(should_skip_unplayable(0), "第一次失败必须跳到下一首");
        assert!(should_skip_unplayable(MAX_AUTO_SKIPS - 1));
        assert!(
            !should_skip_unplayable(MAX_AUTO_SKIPS),
            "连续跳过到达上限后应停下，避免整队列空转"
        );
    }
}
