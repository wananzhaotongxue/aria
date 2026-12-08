//! 顶栏全局搜索页：轻量版只展示单曲结果，并支持「加载更多」。

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Disableable as _, Sizable as _, VirtualListScrollHandle, h_flex, v_flex, v_virtual_list};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use aria_api::model::Song;

use crate::bridge::{Backend, Msg};
use crate::shell::AppShell;
use crate::theme::{
    ACCENT_GREEN_HOVER, ACCENT_GREEN_LIGHT, badge, friendly_error_message, notice_with_icon, row_sizes, title,
};
use crate::views::player::PlayerModel;
use crate::views::tracks::{RowContext, TrackRow, build_rows, current_play_state, song_row};

/// 搜索结果页视图
pub(crate) struct SearchView {
    backend: Backend,
    shell: WeakEntity<AppShell>,
    player: Entity<PlayerModel>,
    /// 当前关键词
    keyword: String,
    songs: Arc<Vec<Song>>,
    /// 预格式化的曲目展示模型
    rows: Arc<Vec<TrackRow>>,
    sizes: Rc<Vec<Size<Pixels>>>,
    scroll_handle: VirtualListScrollHandle,
    /// 下一次要请求的页码（从 1 开始）
    page: u32,
    has_more: bool,
    loading: bool,
    loading_more: bool,
    error: Option<SharedString>,
    /// 请求序号（用于丢弃过期响应）
    request_seq: u64,
    /// 外壳推送的「我喜欢」hash 集合（红心据此切换收藏/取消收藏）
    liked_hashes: Arc<HashSet<String>>,
    _sub: Subscription,
}

impl SearchView {
    /// 创建搜索视图并跟随播放状态
    pub(crate) fn new(
        backend: Backend,
        shell: WeakEntity<AppShell>,
        player: Entity<PlayerModel>,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.observe(&player, |_this, _player, cx| cx.notify());
        Self {
            backend,
            shell,
            player,
            keyword: String::new(),
            songs: Arc::new(Vec::new()),
            rows: Arc::new(Vec::new()),
            sizes: row_sizes(0),
            scroll_handle: VirtualListScrollHandle::new(),
            page: 1,
            has_more: false,
            loading: false,
            loading_more: false,
            error: None,
            request_seq: 0,
            liked_hashes: Arc::new(HashSet::new()),
            _sub: sub,
        }
    }

    /// 接收外壳推送的「我喜欢」hash 集合
    pub(crate) fn set_liked_hashes(&mut self, hashes: Arc<HashSet<String>>, cx: &mut Context<Self>) {
        self.liked_hashes = hashes;
        cx.notify();
    }

    /// 发起一次新的搜索（清空旧结果）
    pub(crate) fn execute_search(&mut self, keyword: String, cx: &mut Context<Self>) {
        self.keyword = keyword;
        self.request_seq += 1;
        self.songs = Arc::new(Vec::new());
        self.rows = Arc::new(Vec::new());
        self.sizes = row_sizes(0);
        self.scroll_handle = VirtualListScrollHandle::new();
        self.page = 1;
        self.has_more = false;
        self.loading = true;
        self.loading_more = false;
        self.error = None;
        cx.notify();
        self.fetch(self.page, cx);
    }

    /// 追加下一页结果
    fn load_more(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.loading_more || !self.has_more {
            return;
        }
        self.loading_more = true;
        cx.notify();
        self.fetch(self.page, cx);
    }

    /// 请求指定页并等待 `Msg::Search` 回到外壳
    fn fetch(&mut self, page: u32, _cx: &mut Context<Self>) {
        let seq = self.request_seq;
        let keyword = self.keyword.clone();
        let app = self.backend.app();
        self.backend.spawn(async move {
            Msg::Search(seq, app.search(&keyword, page).await.map_err(|error| error.to_string()))
        });
    }

    /// 处理搜索响应
    pub(crate) fn on_search(&mut self, seq: u64, result: Result<aria_api::model::Page<Song>, String>, cx: &mut Context<Self>) {
        if seq != self.request_seq {
            return;
        }
        let first_page = self.page == 1;
        self.loading = false;
        self.loading_more = false;
        match result {
            Ok(page) => {
                self.error = None;
                self.has_more = page.has_more();
                self.page += 1;
                if !page.items.is_empty() {
                    let mut songs = (*self.songs).clone();
                    let added = page.items.len();
                    songs.extend(page.items);
                    self.songs = Arc::new(songs);
                    self.rows = Arc::new(build_rows(&self.songs));
                    self.sizes = row_sizes(self.songs.len());
                    let tail = self.songs[self.songs.len() - added..].to_vec();
                    crate::views::tracks::request_qualities(&self.player, &self.backend, &tail, cx);
                }
            }
            Err(error) => {
                tracing::warn!(%error, "搜索失败");
                // 首屏失败才顶掉列表；追加失败保留已有结果，允许重试
                if first_page {
                    self.error = Some(friendly_error_message(&error).into());
                } else {
                    self.has_more = true;
                }
            }
        }
        cx.notify();
    }
}

impl Render for SearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = h_flex()
            .w_full()
            .px_4()
            .pt_4()
            .pb_2()
            .items_center()
            .justify_between()
            .child(
                h_flex()
                    .gap(px(8.0))
                    .items_center()
                    .child(title(if self.keyword.is_empty() {
                        "搜索".to_owned()
                    } else {
                        format!("搜索「{}」", self.keyword)
                    }))
                    .when(!self.songs.is_empty(), |this| {
                        this.child(badge(
                            format!("{} 首", self.songs.len()),
                            ACCENT_GREEN_LIGHT,
                            ACCENT_GREEN_HOVER,
                        ))
                    }),
            );

        let body = if self.keyword.is_empty() {
            notice_with_icon(IconName::Search, "输入关键词后按回车开始搜索")
        } else if self.loading {
            notice_with_icon(IconName::RefreshCw, "正在搜索…")
        } else if let Some(error) = &self.error {
            notice_with_icon(IconName::CircleAlert, error.clone())
        } else if self.songs.is_empty() {
            notice_with_icon(IconName::ListMusic, "没有找到相关歌曲")
        } else {
            let this = cx.entity();
            let sizes = self.sizes.clone();
            let qualities = self.player.read(cx).qualities.clone();
            v_virtual_list(
                this,
                ElementId::Name(SharedString::new_static("search-tracks")),
                sizes,
                move |view, range, _window, cx| {
                    let app: &App = cx;
                    // 外壳推送的「我喜欢」集合，红心据此切换收藏/取消收藏
                    let liked_hashes = view.liked_hashes.clone();
                    let (cur_hash, is_playing) = current_play_state(&view.player, app);
                    range
                        .map(|index| {
                            song_row(
                                index,
                                &RowContext {
                                    queue: &view.songs,
                                    rows: &view.rows,
                                    shell: &view.shell,
                                    backend: &view.backend,
                                    selected_index: None,
                                    on_select: None,
                                    qualities: &qualities,
                                    checked: None,
                                    liked_hashes: Some(liked_hashes.as_ref()),
                                },
                                cur_hash.as_deref(),
                                is_playing,
                            )
                        })
                        .collect::<Vec<_>>()
                },
            )
            .track_scroll(&self.scroll_handle)
            .into_any_element()
        };

        let footer = self.has_more.then(|| {
            div().w_full().flex().justify_center().pt_2().pb_3().child(
                Button::new("search_load_more")
                    .secondary()
                    .small()
                    .label(if self.loading_more { "加载中…" } else { "加载更多" })
                    .disabled(self.loading_more)
                    .on_click(cx.listener(|this, _event, _window, cx| this.load_more(cx))),
            )
        });

        v_flex()
            .size_full()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h(px(0.0))
                    .px_2()
                    .vertical_scrollbar(&self.scroll_handle)
                    .child(body),
            )
            .children(footer)
    }
}
