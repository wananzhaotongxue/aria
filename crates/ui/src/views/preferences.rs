//! 偏好设置抽屉：桌面歌词样式、音质与账号。
//!
//! 精简版只保留「播放 / 发现 / 收藏」三块内容，因此不再占用一个整页做设置，
//! 而是从侧边栏齿轮打开一个右侧抽屉：改完立刻看到浮窗变化，退出后不打断播放。

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use aria_store::{LYRIC_FONT_SIZE_MAX, LYRIC_FONT_SIZE_MIN, LYRIC_OPACITY_MIN};

use crate::bridge::{Backend, CheckInOutcome, Msg};
use crate::desktop_lyrics::{COLOR_PRESETS, LyricStyle, parse_hex_color};
use crate::format::QUALITY_CHOICES;
use crate::shell::AppShell;
use crate::theme::{
    ACCENT_GREEN, ACCENT_GREEN_LIGHT, CARD_BG, CARD_BORDER, SURFACE_HOVER, TEXT_FAINT, TEXT_MUTED, TEXT_PRIMARY,
    hex_rgb,
};
use crate::views::player::PlayerModel;

/// 抽屉宽度
const PANEL_WIDTH: f32 = 340.0;

/// 偏好设置面板
pub(crate) struct PreferencesView {
    backend: Backend,
    shell: WeakEntity<AppShell>,
    player: Entity<PlayerModel>,
    /// 桌面歌词共享状态：这里改，浮窗立刻跟着变
    lyrics: Entity<crate::desktop_lyrics::DesktopLyrics>,
    font_size: Entity<SliderState>,
    opacity: Entity<SliderState>,
    /// 自定义颜色输入框（`#RRGGBB`）
    hex: Entity<InputState>,
    /// 颜色输入是否非法（输入错误时在输入框下方提示）
    hex_error: bool,
    _subs: Vec<Subscription>,
}

impl PreferencesView {
    /// 创建偏好设置面板
    pub(crate) fn new(
        backend: Backend,
        shell: WeakEntity<AppShell>,
        player: Entity<PlayerModel>,
        lyrics: Entity<crate::desktop_lyrics::DesktopLyrics>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let style = lyrics.read(cx).style;

        let font_size = cx.new(|_| {
            SliderState::new()
                .min(LYRIC_FONT_SIZE_MIN)
                .max(LYRIC_FONT_SIZE_MAX)
                .step(1.0)
                .default_value(style.font_size)
        });
        let opacity = cx.new(|_| {
            SliderState::new()
                .min(LYRIC_OPACITY_MIN * 100.0)
                .max(100.0)
                .step(1.0)
                .default_value(style.opacity * 100.0)
        });

        let font_sub = cx.subscribe(&font_size, |this, _state, event: &SliderEvent, cx| {
            let (value, persist) = match event {
                SliderEvent::Change(value) => (*value, false),
                SliderEvent::Release(value) => (*value, true),
            };
            this.update_style(
                |style| style.font_size = slider_value(value).round(),
                persist,
                cx,
            );
        });
        let opacity_sub = cx.subscribe(&opacity, |this, _state, event: &SliderEvent, cx| {
            let (value, persist) = match event {
                SliderEvent::Change(value) => (*value, false),
                SliderEvent::Release(value) => (*value, true),
            };
            this.update_style(
                |style| style.opacity = (slider_value(value) / 100.0).clamp(LYRIC_OPACITY_MIN, 1.0),
                persist,
                cx,
            );
        });

        let hex = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("RRGGBB")
                .default_value(format!("#{:06X}", style.color))
        });
        let hex_sub = cx.subscribe_in(&hex, window, |this, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let value = state.read(cx).value().to_string();
                this.apply_hex(&value, window, cx);
            }
        });

        Self {
            backend,
            shell,
            player,
            lyrics,
            font_size,
            opacity,
            hex,
            hex_error: false,
            _subs: vec![font_sub, opacity_sub, hex_sub],
        }
    }

    /// 修改样式：`persist` 为真时写库（拖拽过程只改内存，松手才落盘）
    fn update_style(&mut self, apply: impl FnOnce(&mut LyricStyle), persist: bool, cx: &mut Context<Self>) {
        let mut style = self.lyrics.read(cx).style;
        apply(&mut style);
        self.lyrics.update(cx, |state, cx| state.apply_style(style, cx));
        if persist {
            self.persist(cx);
        }
        cx.notify();
    }

    /// 把当前样式写入配置文件
    fn persist(&mut self, cx: &mut Context<Self>) {
        let style = self.lyrics.read(cx).style;
        let app = self.backend.app();
        self.backend.spawn(async move {
            match app.update_settings(|settings| style.write_into(&mut settings.desktop_lyrics)) {
                Ok(()) => Msg::Noop,
                Err(error) => Msg::Toast(format!("保存桌面歌词样式失败: {error}")),
            }
        });
    }

    /// 应用自定义颜色输入
    fn apply_hex(&mut self, value: &str, window: &mut Window, cx: &mut Context<Self>) {
        match parse_hex_color(value) {
            Some(color) => {
                self.hex_error = false;
                self.update_style(move |style| style.color = color, true, cx);
                // 回填规范写法，方便用户看出实际生效的颜色
                let normalized = format!("#{color:06X}");
                self.hex.update(cx, |state, cx| {
                    state.set_value(normalized, window, cx);
                });
            }
            None => {
                self.hex_error = true;
                cx.notify();
            }
        }
    }

    /// 切换音质偏好并持久化
    fn set_quality(&mut self, quality: &str, cx: &mut Context<Self>) {
        let quality = quality.to_owned();
        self.player.update(cx, |model, model_cx| {
            model.quality.clone_from(&quality);
            model_cx.notify();
        });
        let app = self.backend.app();
        self.backend.spawn(async move {
            match app.update_settings(|settings| settings.quality = quality) {
                Ok(()) => Msg::Noop,
                Err(error) => Msg::Toast(format!("保存音质失败: {error}")),
            }
        });
        cx.notify();
    }

    /// 退出登录
    fn logout(&mut self) {
        let app = self.backend.app();
        self.backend.spawn(async move {
            match app.logout().await {
                Ok(()) => Msg::LoggedOut,
                Err(error) => Msg::Toast(format!("登出失败: {error}")),
            }
        });
    }

    /// 每日签到：领取当天畅听 VIP（上游按自然日幂等）
    fn check_in(&mut self) {
        let app = self.backend.app();
        self.backend.spawn(async move {
            match app.claim_daily_vip().await {
                Ok(claim) => Msg::CheckIn(Ok(CheckInOutcome {
                    already: claim.already_claimed,
                    hours: claim.recharge_hours,
                })),
                Err(error) => Msg::CheckIn(Err(error.to_string())),
            }
        });
    }

    /// 小标题（分区标题）
    fn section(title: &'static str, hint: &'static str) -> impl IntoElement {
        v_flex()
            .gap(px(2.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .text_color(TEXT_PRIMARY)
                    .child(title),
            )
            .child(div().text_size(px(11.0)).text_color(TEXT_FAINT).child(hint))
    }

    /// 行标题 + 右侧当前值
    fn row_label(title: &'static str, value: impl Into<SharedString>) -> impl IntoElement {
        h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .child(div().text_xs().text_color(TEXT_MUTED).child(title))
            .child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(TEXT_FAINT)
                    .child(value.into()),
            )
    }
}

/// 提取滑块浮点数值
fn slider_value(value: SliderValue) -> f32 {
    match value {
        SliderValue::Single(single) => single.max(0.0),
        SliderValue::Range(start, _) => start.max(0.0),
    }
}

/// 开 / 关状态按钮（统一样式，避免每处各写一遍）
fn switch_button(id: &'static str, on: bool) -> Button {
    let button = Button::new(id).small().label(if on { "已开启" } else { "已关闭" });
    if on { button.primary() } else { button.ghost() }
}

impl Render for PreferencesView {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (style, enabled) = {
            let state = self.lyrics.read(cx);
            (state.style, state.enabled)
        };
        let quality = self.player.read(cx).quality.clone();
        let logged_in = self.backend.app().is_logged_in();
        let shell_close = self.shell.clone();
        let shell_lyrics = self.shell.clone();

        let lyrics_section = v_flex()
            .w_full()
            .gap(px(10.0))
            .child(Self::section("桌面歌词", "置顶悬浮在桌面，跟随播放进度逐句高亮"))
            // 开关
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .gap(px(1.0))
                            .child(div().text_xs().text_color(TEXT_PRIMARY).child("显示桌面歌词"))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(TEXT_FAINT)
                                    .child("开启后可用鼠标拖动浮窗到任意位置"),
                            ),
                    )
                    .child(
                        switch_button("pref_lyrics_switch", enabled).on_click(move |_event, _window, cx| {
                            shell_lyrics
                                .update(cx, |shell, cx| shell.toggle_desktop_lyrics(cx))
                                .ok();
                        }),
                    ),
            )
            // 字号
            .child(
                v_flex()
                    .w_full()
                    .gap(px(4.0))
                    .child(Self::row_label("字号", format!("{:.0} px", style.font_size)))
                    .child(
                        Slider::new(&self.font_size)
                            .w_full()
                            .bg(ACCENT_GREEN)
                            .text_color(ACCENT_GREEN),
                    ),
            )
            // 颜色
            .child(
                v_flex()
                    .w_full()
                    .gap(px(6.0))
                    .child(Self::row_label("颜色", format!("#{:06X}", style.color)))
                    .child(
                        h_flex()
                            .w_full()
                            .gap(px(8.0))
                            .flex_wrap()
                            .children(COLOR_PRESETS.iter().enumerate().map(|(index, (_name, preset))| {
                                let preset = *preset;
                                let active = (style.color & 0x00FF_FFFF) == preset;
                                div()
                                    .id(("pref_lyric_color", index))
                                    .role(Role::Button)
                                    .cursor_pointer()
                                    .size(px(22.0))
                                    .rounded_full()
                                    .bg(hex_rgb(preset))
                                    .border_1()
                                    .border_color(if active { ACCENT_GREEN } else { CARD_BORDER })
                                    .on_click(cx.listener(move |this, _event, window, cx| {
                                        this.hex_error = false;
                                        this.update_style(move |style| style.color = preset, true, cx);
                                        let normalized = format!("#{preset:06X}");
                                        this.hex.update(cx, |state, cx| {
                                            state.set_value(normalized, window, cx);
                                        });
                                    }))
                            })),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(30.0))
                            .rounded(px(6.0))
                            .bg(SURFACE_HOVER)
                            .border_1()
                            .border_color(if self.hex_error { hex_rgb(0xef4444) } else { CARD_BORDER })
                            .child(
                                Input::new(&self.hex)
                                    .appearance(false)
                                    .w_full()
                                    .h_full()
                                    .px_2()
                                    .prefix(
                                        Icon::new(IconName::Sparkles)
                                            .size(px(12.0))
                                            .text_color(TEXT_FAINT),
                                    )
                                    .cleanable(true),
                            ),
                    )
                    .when(self.hex_error, |this| {
                        this.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(hex_rgb(0xef4444))
                                .child("颜色格式不正确，请输入 #RRGGBB"),
                        )
                    }),
            )
            // 不透明度
            .child(
                v_flex()
                    .w_full()
                    .gap(px(4.0))
                    .child(Self::row_label(
                        "不透明度",
                        format!("{:.0}%", style.opacity * 100.0),
                    ))
                    .child(
                        Slider::new(&self.opacity)
                            .w_full()
                            .bg(ACCENT_GREEN)
                            .text_color(ACCENT_GREEN),
                    ),
            )
            // 下一句 / 底板
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(div().text_xs().text_color(TEXT_MUTED).child("显示下一句"))
                    .child(
                        switch_button("pref_lyrics_next", style.show_next).on_click(cx.listener(
                            |this, _event, _window, cx| {
                                let next = !this.lyrics.read(cx).style.show_next;
                                this.update_style(move |style| style.show_next = next, true, cx);
                            },
                        )),
                    ),
            );

        let quality_section = v_flex()
            .w_full()
            .gap(px(8.0))
            .child(Self::section("音质", "优先使用的取址档位，上游不支持时自动回退"))
            .child(
                v_flex()
                    .w_full()
                    .gap(px(4.0))
                    .children(QUALITY_CHOICES.iter().map(|(id, label)| {
                        let id = *id;
                        let active = quality == id;
                        h_flex()
                            .id(SharedString::from(format!("pref_quality_{id}")))
                            .role(Role::Button)
                            .w_full()
                            .h(px(30.0))
                            .px_2()
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .items_center()
                            .justify_between()
                            .when(active, |this| this.bg(ACCENT_GREEN_LIGHT).text_color(ACCENT_GREEN))
                            .when(!active, |this| this.hover(|style| style.bg(SURFACE_HOVER)))
                            .on_click(cx.listener(move |this, _event, _window, cx| {
                                this.set_quality(id, cx);
                            }))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(if active {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if active { ACCENT_GREEN } else { TEXT_PRIMARY })
                                    .child(*label),
                            )
                            .when(active, |this| {
                                this.child(Icon::new(IconName::Check).size(px(12.0)).text_color(ACCENT_GREEN))
                            })
                    })),
            );

        let account_section = v_flex()
            .w_full()
            .gap(px(8.0))
            .child(Self::section("账号", "退出后本地收藏与缓存仍保留在这台电脑上"))
            .child(
                Button::new("pref_checkin")
                    .small()
                    .icon(IconName::Calendar)
                    .label("每日签到")
                    .when(logged_in, |this| this.on_click(cx.listener(|this, _event, _window, cx| {
                        this.check_in();
                    }))),
            )
            .child(
                Button::new("pref_logout")
                    .danger()
                    .small()
                    .icon(IconName::LogOut)
                    .label(if logged_in { "退出登录" } else { "去登录" })
                    .on_click(cx.listener(|this, _event, _window, cx| {
                        if this.backend.app().is_logged_in() {
                            this.logout();
                        } else {
                            this.shell
                                .update(cx, |shell, cx| shell.set_nav(crate::bridge::Nav::Login, cx))
                                .ok();
                        }
                    })),
            );

        v_flex()
            .id("preferences_panel")
            .w(px(PANEL_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(CARD_BG)
            .border_l_1()
            .border_color(CARD_BORDER)
            .shadow_lg()
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .h(px(48.0))
                    .px_4()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(CARD_BORDER)
                    .child(
                        h_flex()
                            .gap(px(6.0))
                            .items_center()
                            .child(Icon::new(IconName::Settings).size(px(14.0)).text_color(ACCENT_GREEN))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(TEXT_PRIMARY)
                                    .child("偏好设置"),
                            ),
                    )
                    .child(
                        Button::new("pref_close")
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .tooltip("关闭")
                            .on_click(move |_event, _window, cx| {
                                shell_close.update(cx, |shell, cx| shell.close_preferences(cx)).ok();
                            }),
                    ),
            )
            .child(
                v_flex()
                    .id("preferences_scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .p_4()
                    .gap(px(18.0))
                    .overflow_y_scrollbar()
                    .child(lyrics_section)
                    .child(quality_section)
                    .child(account_section),
            )
    }
}
