//! 桌面歌词：独立置顶浮窗、共享样式状态与配色预设。
//!
//! 桌面歌词是一个**独立窗口**：`WindowKind::PopUp` 在 Windows 后端对应
//! `WS_EX_TOPMOST | WS_EX_TOOLWINDOW`（置顶、不进任务栏、无标题栏），
//! 再配 `WindowBackgroundAppearance::Transparent` 得到透明底。
//!
//! 歌词行与样式只存一份（[`DesktopLyrics`]），浮窗与主界面同时观察它，
//! 避免两边各存一份后出现「设置里改了颜色、浮窗还是旧色」的割裂。

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::v_flex;
use gpui_kit::*;
use aria_api::model::LyricLine;
use aria_store::DesktopLyricSettings;

use crate::format::lyric_index;
use crate::theme::hex_rgb;
use crate::views::player::PlayerModel;

/// 浮窗距离屏幕底部的留白
const WINDOW_BOTTOM_GAP: f32 = 48.0;
/// 拿不到显示器信息时的兜底分辨率
const FALLBACK_DISPLAY: (f32, f32) = (1280.0, 800.0);

/// 主歌词行高倍率。
///
/// 中文字体在字号较大时字形会溢出 1em 行盒（ascent 高、descent 深），
/// 行高给 1.25 时 `line_clamp` 触发的 `overflow:hidden` 会把字顶切掉一截。
/// 1.45 给足上下余量，字形完整可见。
const LINE_HEIGHT_RATIO: f32 = 1.45;

/// 按字号算出浮窗尺寸：窗口只比文字本身略大一圈，避免大片空白区域挡住鼠标
fn window_size(font_size: f32, show_next: bool) -> (f32, f32) {
    let width = (font_size * 15.0).clamp(320.0, 820.0);
    // 主歌词最多两行（`line_clamp(2)`），开了「下一句」再叠一行小字。
    // 窗口画布按 GPUI 边缘裁切，给少了第二行会整个看不见。
    // 行高必须与渲染里的估算一致，否则命中区会算矮把字切掉。
    let mut height = font_size * 2.0 * LINE_HEIGHT_RATIO;
    if show_next {
        height += 6.0 + font_size * 0.58 * LINE_HEIGHT_RATIO;
    }
    (width, (height + 24.0).clamp(88.0, 300.0))
}

/// 量出文本在给定字号下的自然宽度（逻辑像素）
///
/// 浮窗尺寸按字号估算，往往比一句歌词宽得多；命中区域要贴着文字收缩，
/// 就必须知道这段文字真实画出来有多宽。
fn text_width(window: &Window, text: &str, font_size: f32, weight: FontWeight) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let style = window.text_style();
    let run = TextRun {
        len: text.len(),
        font: Font {
            family: style.font_family,
            features: style.font_features,
            fallbacks: style.font_fallbacks,
            weight,
            style: style.font_style,
        },
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let layout = window
        .text_system()
        .layout_line(text, px(font_size), std::slice::from_ref(&run), None);
    f32::from(layout.width)
}

/// 常用配色预设（名称仅用于设置面板的无障碍标签）
pub(crate) const COLOR_PRESETS: [(&str, u32); 8] = [
    ("月光白", 0xF8_FA_FC),
    ("暖沙金", 0xFD_E6_8A),
    ("樱花粉", 0xF9_A8_D4),
    ("湖水青", 0x7D_D3_FC),
    ("薄荷绿", 0x86_EF_AC),
    ("薰衣草", 0xC4_B5_FD),
    ("琥珀橙", 0xFB_BF_24),
    ("烈焰红", 0xF8_71_71),
];

/// 桌面歌词的可调样式（与持久化的 [`DesktopLyricSettings`] 一一对应）
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct LyricStyle {
    /// 文字颜色（`0xRRGGBB`）
    pub(crate) color: u32,
    /// 字号（逻辑像素）
    pub(crate) font_size: f32,
    /// 整体不透明度
    pub(crate) opacity: f32,
    /// 是否显示下一句
    pub(crate) show_next: bool,
}

impl LyricStyle {
    /// 从持久化配置还原样式
    pub(crate) fn from_settings(settings: &DesktopLyricSettings) -> Self {
        Self {
            color: settings.color,
            font_size: settings.font_size,
            opacity: settings.opacity,
            show_next: settings.show_next,
        }
    }

    /// 把样式写回持久化配置（只覆盖样式字段，不动开关）
    pub(crate) fn write_into(self, settings: &mut DesktopLyricSettings) {
        settings.color = self.color;
        settings.font_size = self.font_size;
        settings.opacity = self.opacity;
        settings.show_next = self.show_next;
    }
}

/// 桌面歌词共享状态：开关、样式、当前歌词
pub(crate) struct DesktopLyrics {
    /// 用户是否要求显示桌面歌词
    pub(crate) enabled: bool,
    /// 可调样式
    pub(crate) style: LyricStyle,
    /// 当前曲目的逐行歌词
    pub(crate) lines: Arc<Vec<LyricLine>>,
    /// 预渲染文本（渲染期零分配）
    texts: Arc<Vec<SharedString>>,
    /// 取词失败时的提示
    pub(crate) status: Option<SharedString>,
    /// 当前曲目标题（前奏、尾奏还没有歌词行时用它占位）
    pub(crate) title: SharedString,
}

impl DesktopLyrics {
    /// 按持久化配置创建初始状态
    pub(crate) fn new(settings: &DesktopLyricSettings) -> Self {
        Self {
            enabled: settings.enabled,
            style: LyricStyle::from_settings(settings),
            lines: Arc::new(Vec::new()),
            texts: Arc::new(Vec::new()),
            status: None,
            title: SharedString::new_static("Aria 桌面歌词"),
        }
    }

    /// 切换开关（调用方负责持久化与窗口显隐）
    pub(crate) fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        cx.notify();
    }

    /// 更新样式
    pub(crate) fn apply_style(&mut self, style: LyricStyle, cx: &mut Context<Self>) {
        if self.style == style {
            return;
        }
        self.style = style;
        cx.notify();
    }

    /// 设置当前曲目的歌词
    pub(crate) fn set_lyrics(&mut self, title: SharedString, result: Result<Vec<LyricLine>, String>, cx: &mut Context<Self>) {
        self.title = title;
        match result {
            Ok(lines) => {
                self.texts = Arc::new(
                    lines
                        .iter()
                        .map(|line| SharedString::from(line.text.as_str()))
                        .collect(),
                );
                self.lines = Arc::new(lines);
                self.status = None;
            }
            Err(error) => {
                self.texts = Arc::new(Vec::new());
                self.lines = Arc::new(Vec::new());
                self.status = Some(error.into());
            }
        }
        cx.notify();
    }

    /// 清空歌词（退出登录、停止播放）
    pub(crate) fn clear(&mut self, cx: &mut Context<Self>) {
        self.lines = Arc::new(Vec::new());
        self.texts = Arc::new(Vec::new());
        self.status = None;
        self.title = SharedString::new_static("Aria 桌面歌词");
        cx.notify();
    }

    /// 取指定行的展示文本
    fn text_at(&self, index: usize) -> Option<SharedString> {
        self.texts.get(index).cloned()
    }

    /// 当前行与下一行（同一时刻取一次，保证两句来自同一快照）
    fn current_and_next(&self, position_ms: u64) -> (Option<SharedString>, Option<SharedString>) {
        let current = lyric_index(&self.lines, position_ms);
        let current_text = current.and_then(|index| self.text_at(index));
        // 只有确实有下一行时才给出文本：最后一句后面不该再挂一句空行
        let next_text = current
            .and_then(|index| index.checked_add(1))
            .and_then(|index| self.text_at(index))
            .filter(|text| !text.is_empty());
        (current_text, next_text)
    }
}

/// 桌面歌词浮窗视图
pub(crate) struct DesktopLyricsView {
    player: Entity<PlayerModel>,
    state: Entity<DesktopLyrics>,
    /// 是否已经完成首帧的窗口外观调整（只需做一次）
    backdrop_cleared: bool,
    /// 是否已经启动置顶看门狗（只需一次）
    topmost_watch: bool,
    /// 建窗后要还原到的位置（逻辑像素）
    restore_pos: Option<(f32, f32)>,
    /// 已应用的命中区域（逻辑像素，四舍五入后比较，变化时才重建）
    hit_region: Option<(i32, i32, i32, i32)>,
    _subs: Vec<Subscription>,
}

impl DesktopLyricsView {
    /// 创建浮窗视图并跟随播放进度与样式变化
    pub(crate) fn new(
        player: Entity<PlayerModel>,
        state: Entity<DesktopLyrics>,
        restore_pos: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) -> Self {
        // 播放进度每 180ms 通知一次：只在「当前行变了」时由渲染结果决定是否重绘，
        // 这里直接跟随通知即可（浮窗很小，重绘代价可以忽略）。
        let player_sub = cx.observe(&player, |_this, _player, cx| cx.notify());
        let state_sub = cx.observe(&state, |_this, _state, cx| cx.notify());
        Self {
            player,
            state,
            backdrop_cleared: false,
            topmost_watch: false,
            restore_pos,
            hit_region: None,
            _subs: vec![player_sub, state_sub],
        }
    }
}

impl Render for DesktopLyricsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 首帧关掉系统背景材质与窗口装饰（只要文字），并把窗口挪回记忆位置
        if !self.backdrop_cleared {
            self.backdrop_cleared = true;
            crate::win_accent::disable_lyrics_backdrop(window);
            if let Some((x, y)) = self.restore_pos {
                crate::win_accent::move_window(window, x, y);
            }
            // 置顶看门狗：主窗口或应用自己的菜单/对话框激活后可能抢到浮窗上面，
            // 每秒把浮窗重新插回置顶层顶部，保证歌词始终最优先显示。
            if !self.topmost_watch {
                self.topmost_watch = true;
                cx.spawn_in(window, async move |this, cx| {
                    loop {
                        cx.background_executor().timer(Duration::from_secs(1)).await;
                        let alive = this
                            .update_in(cx, |_view, window, _cx| {
                                crate::win_accent::ensure_topmost(window);
                            })
                            .is_ok();
                        if !alive {
                            return;
                        }
                    }
                })
                .detach();
            }
            // gpui-component 会给每个窗口的根视图铺一层主题底色，不清掉的话
            // 文字背后就是一块半透明面板。根视图要等首帧之后才挂载，所以延一帧再清。
            window.defer(cx, move |window, cx| {
                if let Some(Some(root)) = window.root::<gpui_kit::base::Root>() {
                    root.update(cx, |root, cx| {
                        root.style().background = Some(hsla(0.0, 0.0, 0.0, 0.0).into());
                        cx.notify();
                    });
                }
            });
        }

        let (enabled, style, lines, status, title) = {
            let state = self.state.read(cx);
            (
                state.enabled,
                state.style,
                state.lines.len(),
                state.status.clone(),
                state.title.clone(),
            )
        };

        // 已关闭：窗口正在销毁，不再渲染内容（避免关窗瞬间闪一行旧歌词）
        if !enabled {
            return div().size_full().into_any_element();
        }

        let position = self.player.read(cx).snapshot.position_ms;
        // 文字的可折行上限跟随窗口宽度，换字号重建窗口后也不会溢出
        let text_max_w = f32::from(window.bounds().size.width) - 24.0;
        let has_lines = lines > 0;
        let (current_text, mut next_text) = {
            let state = self.state.read(cx);
            state.current_and_next(position)
        };
        // 设置里关了「下一句」就不显示：窗口高度也是按这个开关算的
        if !style.show_next {
            next_text = None;
        }

        // 主体文案：当前行 → 前奏/尾奏占位标题 → 取词失败提示
        let primary = current_text
            .or_else(|| {
                if has_lines {
                    Some(SharedString::from(format!("♪ {}", title.as_ref())))
                } else {
                    status
                }
            })
            .unwrap_or_else(|| SharedString::new_static("暂无歌词"));

        // 命中区域贴着文字收缩：窗口尺寸是按字号估的，比一句话宽得多，
        // 不收缩的话歌词四周一大片空白都会吃掉鼠标，下面的窗口点不动。
        let window_w = f32::from(window.bounds().size.width);
        let window_h = f32::from(window.bounds().size.height);
        let primary_w = text_width(window, primary.as_ref(), style.font_size, FontWeight::BOLD);
        let next_w = next_text.as_ref().map_or(0.0, |text| {
            text_width(window, text.as_ref(), style.font_size * 0.58, FontWeight::NORMAL)
        });
        // 主歌词最多折两行（line_clamp(2)），行高用 LINE_HEIGHT_RATIO
        let primary_lines = (primary_w / text_max_w.max(1.0)).ceil().clamp(1.0, 2.0);
        let mut block_h = primary_lines * style.font_size * LINE_HEIGHT_RATIO;
        if next_text.is_some() {
            block_h += 6.0 + style.font_size * 0.58 * LINE_HEIGHT_RATIO;
        }
        // 每侧留出 12px / 12px 余量：区域同时裁剪绘制，贴太紧会把字切掉
        let block_w = primary_w.min(text_max_w).max(next_w.min(text_max_w));
        // 兜底：文字块（含余量）装不进窗口时，命中区就用整窗。
        // `SetWindowRgn` 会连绘制一起裁掉，区域一旦比文字矮，歌词字顶就被切掉——
        // 那种情况宁可整窗可点，也不能少半个字。
        let region = if block_h + 24.0 >= window_h || block_w + 24.0 >= window_w {
            (0, 0, window_w.round() as i32, window_h.round() as i32)
        } else {
            (
                (((window_w - block_w) / 2.0) - 12.0).max(0.0).round() as i32,
                (((window_h - block_h) / 2.0) - 12.0).max(0.0).round() as i32,
                (block_w + 24.0).min(window_w).round() as i32,
                (block_h + 24.0).min(window_h).round() as i32,
            )
        };
        if self.hit_region != Some(region) {
            self.hit_region = Some(region);
            let (x, y, width, height) = region;
            crate::win_accent::set_lyrics_hit_region(
                window,
                x as f32,
                y as f32,
                width as f32,
                height as f32,
            );
        }

        let primary_label = div()
            .max_w(px(text_max_w))
            .text_center()
            .text_size(px(style.font_size))
            .font_weight(FontWeight::BOLD)
            .text_color(hex_rgb(style.color))
            .line_height(relative(LINE_HEIGHT_RATIO))
            .line_clamp(2)
            .child(primary);

        let next_label = next_text.map(|text| {
            div()
                .max_w(px(text_max_w))
                .mt(px(6.0))
                .text_center()
                .text_size(px(style.font_size * 0.58))
                .font_weight(FontWeight::NORMAL)
                .text_color(hex_rgb(style.color))
                .line_height(relative(LINE_HEIGHT_RATIO))
                .line_clamp(1)
                .child(text)
        });

        // 只渲染文字：没有底板、没有边框、也没有任何播放控制按钮
        div()
            .id("desktop_lyrics_root")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .opacity(style.opacity)
            .child(
                v_flex()
                    .items_center()
                    .justify_center()
                    // 歌词区域是窗口拖动区（Windows 上命中 HTCAPTION，交给系统原生拖动）
                    .window_control_area(WindowControlArea::Drag)
                    .child(primary_label)
                    .children(next_label),
            )
            .into_any_element()
    }
}

/// 桌面歌词浮窗的窗口参数：无边框、透明、置顶；有记忆位置就还原，否则屏幕底部居中
pub(crate) fn window_options(cx: &App, saved_pos: Option<(f32, f32)>, style: LyricStyle) -> WindowOptions {
    let (width, height) = window_size(style.font_size, style.show_next);
    let (origin, display_size) = cx.primary_display().map_or_else(
        || (point(px(0.0), px(0.0)), size(px(FALLBACK_DISPLAY.0), px(FALLBACK_DISPLAY.1))),
        |display| {
            let bounds = display.bounds();
            (bounds.origin, bounds.size)
        },
    );

    let (x, y) = saved_pos.unwrap_or_else(|| {
        (
            f32::from(origin.x) + (f32::from(display_size.width) - width) / 2.0,
            f32::from(origin.y)
                + (f32::from(display_size.height) - height - WINDOW_BOTTOM_GAP).max(0.0),
        )
    });

    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(x.max(0.0)), px(y.max(0.0))),
            size(px(width), px(height)),
        ))),
        // PopUp = 置顶浮窗（Windows: WS_EX_TOPMOST），不抢焦点也不占任务栏
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        // 客户区完全透明：首帧再关掉系统背景材质，窗口内只剩文字
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("aria.desktop-lyrics".to_owned()),
        ..Default::default()
    }
}

/// 解析 `#RRGGBB` / `RRGGBB`（也接受 `#RGB` 简写）为 `0xRRGGBB`
pub(crate) fn parse_hex_color(input: &str) -> Option<u32> {
    let trimmed = input.trim().trim_start_matches('#');
    let value = match trimmed.len() {
        3 => {
            let mut expanded = String::with_capacity(6);
            for ch in trimmed.chars() {
                expanded.push(ch);
                expanded.push(ch);
            }
            u32::from_str_radix(&expanded, 16).ok()?
        }
        6 => u32::from_str_radix(trimmed, 16).ok()?,
        _ => return None,
    };
    Some(value & 0x00FF_FFFF)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::pedantic)]

    use super::{LyricStyle, parse_hex_color};
    use aria_store::DesktopLyricSettings;

    #[test]
    fn hex_colors_accept_common_spellings() {
        assert_eq!(parse_hex_color("#F8FAFC"), Some(0xF8_FA_FC));
        assert_eq!(parse_hex_color("f8fafc"), Some(0xF8_FA_FC));
        assert_eq!(parse_hex_color("  #abc "), Some(0xAA_BB_CC), "三色简写要展开");
        assert_eq!(parse_hex_color("#12345"), None, "长度不对必须拒绝");
        assert_eq!(parse_hex_color("#gggggg"), None, "非十六进制必须拒绝");
        assert_eq!(parse_hex_color(""), None);
    }

    #[test]
    fn style_round_trips_through_settings() {
        let settings = DesktopLyricSettings {
            enabled: true,
            color: 0x11_22_33,
            font_size: 40.0,
            opacity: 0.6,
            show_next: false,
            ..DesktopLyricSettings::default()
        };
        let style = LyricStyle::from_settings(&settings);
        assert_eq!(style.color, 0x11_22_33);
        assert_eq!(style.font_size, 40.0);
        assert!(!style.show_next);

        let mut target = DesktopLyricSettings::default();
        // 写回时不能动开关：开关是另一条独立的状态
        style.write_into(&mut target);
        assert!(!target.enabled, "写样式不得修改开关");
        assert_eq!(target.color, 0x11_22_33);
        assert_eq!(target.opacity, 0.6);
    }
}
