//! 存储层数据结构（账号、配置与播放模式）。

use serde::{Deserialize, Serialize};

/// 默认音量
const DEFAULT_VOLUME: f32 = 0.8;
/// 默认偏好音质
const DEFAULT_QUALITY: &str = "flac";
/// 默认缓存上限（2GB）
const DEFAULT_MAX_CACHE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// 登录账号信息
///
/// 所有字段都带 `#[serde(default)]`：旧版本落盘的记录缺少新字段时必须能读回来，
/// 否则一次升级就会让全部账号记录反序列化失败。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// 用户 ID（兼作密钥环用户名）
    #[serde(default)]
    pub userid: i64,
    /// 登录令牌（内存持有，不直接落盘）
    #[serde(default)]
    pub token: String,
    /// VIP 会员类型
    #[serde(default)]
    pub vip_type: i64,
    /// VIP 令牌（内存持有，不直接落盘）
    #[serde(default)]
    pub vip_token: String,
    /// 用户昵称
    #[serde(default)]
    pub nickname: String,
}

/// 播放循环模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayMode {
    /// 列表循环
    #[default]
    ListLoop,
    /// 单曲循环
    SingleLoop,
    /// 随机播放
    Shuffle,
}

/// 桌面歌词默认字号（逻辑像素）
const DEFAULT_LYRIC_FONT_SIZE: f32 = 30.0;
/// 桌面歌词默认文字颜色（近白，任何壁纸下都足够清晰）
const DEFAULT_LYRIC_COLOR: u32 = 0xF8_FA_FC;
/// 桌面歌词默认不透明度
const DEFAULT_LYRIC_OPACITY: f32 = 1.0;
/// 桌面歌词字号下限（再小就看不清了）
pub const LYRIC_FONT_SIZE_MIN: f32 = 14.0;
/// 桌面歌词字号上限（再大单行歌词会被窗口裁掉）
pub const LYRIC_FONT_SIZE_MAX: f32 = 56.0;
/// 桌面歌词不透明度下限（完全透明等于看不见，保留最低可读性）
pub const LYRIC_OPACITY_MIN: f32 = 0.25;

/// 桌面歌词的显示样式与开关
///
/// 所有字段都带 `#[serde(default …)]`：老版本落的配置没有这一节，
/// 必须回落到默认值，而不是让整个配置反序列化失败。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopLyricSettings {
    /// 下次启动时是否自动显示桌面歌词
    #[serde(default)]
    pub enabled: bool,
    /// 文字颜色（`0xRRGGBB`）
    #[serde(default = "default_lyric_color")]
    pub color: u32,
    /// 字号（逻辑像素，见 [`LYRIC_FONT_SIZE_MIN`] / [`LYRIC_FONT_SIZE_MAX`]）
    #[serde(default = "default_lyric_font_size")]
    pub font_size: f32,
    /// 整体不透明度（`LYRIC_OPACITY_MIN..=1.0`）
    #[serde(default = "default_lyric_opacity")]
    pub opacity: f32,
    /// 是否在下方补一行「下一句」
    #[serde(default = "default_true")]
    pub show_next: bool,
    /// 上次浮窗所在位置（逻辑像素，屏幕坐标）；`None` 表示默认贴底居中
    #[serde(default)]
    pub pos_x: Option<f32>,
    /// 上次浮窗所在位置（逻辑像素，屏幕坐标）；`None` 表示默认贴底居中
    #[serde(default)]
    pub pos_y: Option<f32>,
}

impl Default for DesktopLyricSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            color: DEFAULT_LYRIC_COLOR,
            font_size: DEFAULT_LYRIC_FONT_SIZE,
            opacity: DEFAULT_LYRIC_OPACITY,
            show_next: true,
            pos_x: None,
            pos_y: None,
        }
    }
}

impl DesktopLyricSettings {
    /// 收敛到可用范围：颜色只保留低 24 位，字号与不透明度夹到边界内，
    /// 非有限值（NaN / ±inf）同样夹成边界，避免把非法值写进渲染管线。
    #[must_use]
    pub fn normalized(&self) -> Self {
        Self {
            enabled: self.enabled,
            color: self.color & 0x00FF_FFFF,
            font_size: clamp_or(self.font_size, LYRIC_FONT_SIZE_MIN, LYRIC_FONT_SIZE_MAX),
            opacity: clamp_or(self.opacity, LYRIC_OPACITY_MIN, 1.0),
            show_next: self.show_next,
            pos_x: self.pos_x.filter(|value| value.is_finite()),
            pos_y: self.pos_y.filter(|value| value.is_finite()),
        }
    }
}

/// 把数值夹进 `[min, max]`；NaN 返回 `min`（比把 NaN 写进渲染管线安全），
/// 正负无穷按边界收敛。
fn clamp_or(value: f32, min: f32, max: f32) -> f32 {
    if value.is_nan() { min } else { value.clamp(min, max) }
}

/// 用户配置项
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// 播放音量（0.0..=1.0）
    #[serde(default = "default_volume")]
    pub volume: f32,
    /// 偏好音质
    ///
    /// 取值是上游音质标识（`128` / `320` / `flac` / `viper_tape` 等）。
    /// 规范枚举由接口层（`aria-api`）拥有，本层不反向依赖它，只做字符串存取。
    #[serde(default = "default_quality")]
    pub quality: String,
    /// 自定义缓存目录（为空使用系统默认路径）
    #[serde(default)]
    pub cache_dir: Option<String>,
    /// 缓存上限（字节）
    #[serde(default = "default_max_cache_bytes")]
    pub max_cache_bytes: u64,
    /// 播放模式
    #[serde(default)]
    pub play_mode: PlayMode,
    /// 是否处于静音状态
    #[serde(default)]
    pub muted: bool,
    /// 桌面歌词样式
    ///
    /// 旧版本把这一项存成布尔开关，反序列化时兼容两种格式。
    #[serde(default, deserialize_with = "deserialize_desktop_lyrics")]
    pub desktop_lyrics: DesktopLyricSettings,
}

/// 默认音量（供 serde 使用）
fn default_volume() -> f32 {
    DEFAULT_VOLUME
}

/// 默认偏好音质（供 serde 使用）
fn default_quality() -> String {
    DEFAULT_QUALITY.to_owned()
}

/// 默认缓存上限（供 serde 使用）
fn default_max_cache_bytes() -> u64 {
    DEFAULT_MAX_CACHE_BYTES
}

/// 默认为真（供 serde 使用）
fn default_true() -> bool {
    true
}

/// 桌面歌词默认颜色（供 serde 使用）
fn default_lyric_color() -> u32 {
    DEFAULT_LYRIC_COLOR
}

/// 桌面歌词默认字号（供 serde 使用）
fn default_lyric_font_size() -> f32 {
    DEFAULT_LYRIC_FONT_SIZE
}

/// 桌面歌词默认不透明度（供 serde 使用）
fn default_lyric_opacity() -> f32 {
    DEFAULT_LYRIC_OPACITY
}

/// 兼容旧版本把 `desktop_lyrics` 存成布尔开关的配置
#[derive(Deserialize)]
#[serde(untagged)]
enum DesktopLyricsCompat {
    /// 当前格式：完整样式对象
    Settings(DesktopLyricSettings),
    /// 旧格式：单个开关，剩余字段回落默认值
    Enabled(bool),
}

/// 同时接受完整样式对象与旧版布尔开关
fn deserialize_desktop_lyrics<'de, D>(deserializer: D) -> Result<DesktopLyricSettings, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(match DesktopLyricsCompat::deserialize(deserializer)? {
        DesktopLyricsCompat::Settings(settings) => settings,
        DesktopLyricsCompat::Enabled(enabled) => DesktopLyricSettings {
            enabled,
            ..DesktopLyricSettings::default()
        },
    })
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: DEFAULT_VOLUME,
            quality: DEFAULT_QUALITY.to_owned(),
            cache_dir: None,
            max_cache_bytes: DEFAULT_MAX_CACHE_BYTES,
            play_mode: PlayMode::default(),
            muted: false,
            desktop_lyrics: DesktopLyricSettings::default(),
        }
    }
}

impl Settings {
    /// 归一化配置：把音量收敛到 `0.0..=1.0`。
    ///
    /// 音量超出范围时按边界收敛（而不是让下游拿到越界值导致削波或静音）；
    /// 非有限值（NaN / ±inf）无法收敛，由调用方拒绝。
    #[must_use]
    pub fn normalized(&self) -> Self {
        let mut normalized = self.clone();
        normalized.volume = self.volume.clamp(0.0, 1.0);
        normalized.desktop_lyrics = self.desktop_lyrics.normalized();
        normalized
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::float_cmp)]

    use super::*;

    #[test]
    fn volume_is_clamped_into_range() {
        let loud = Settings {
            volume: 3.5,
            ..Settings::default()
        };
        assert_eq!(loud.normalized().volume, 1.0);

        let quiet = Settings {
            volume: -2.0,
            ..Settings::default()
        };
        assert_eq!(quiet.normalized().volume, 0.0);

        let fine = Settings {
            volume: 0.42,
            ..Settings::default()
        };
        assert_eq!(fine.normalized().volume, 0.42);
    }

    #[test]
    fn legacy_settings_without_new_fields_still_deserialize() {
        // 旧版本落盘的配置缺少 play_mode / cache_dir / desktop_lyrics，必须回落到默认值
        let legacy = br#"{"volume":0.5,"quality":"128","max_cache_bytes":10}"#;
        let settings: Settings = serde_json::from_slice(legacy).unwrap();
        assert_eq!(settings.volume, 0.5);
        assert_eq!(settings.quality, "128");
        assert_eq!(settings.cache_dir, None);
        assert_eq!(settings.play_mode, PlayMode::ListLoop);
        assert!(!settings.muted);
        assert_eq!(settings.desktop_lyrics, DesktopLyricSettings::default());
        assert!(!settings.desktop_lyrics.enabled, "老配置默认不弹桌面歌词");
    }

    #[test]
    fn legacy_desktop_lyrics_flag_still_deserializes() {
        // 更早的版本把 desktop_lyrics 存成布尔开关，读取时不能整份配置失败
        let legacy = br#"{"volume":0.5,"desktop_lyrics":true}"#;
        let settings: Settings = serde_json::from_slice(legacy).unwrap();
        assert!(settings.desktop_lyrics.enabled);
        assert_eq!(settings.desktop_lyrics.color, DEFAULT_LYRIC_COLOR);
        assert_eq!(settings.desktop_lyrics.font_size, DEFAULT_LYRIC_FONT_SIZE);
    }

    #[test]
    fn desktop_lyric_settings_are_clamped() {
        let wild = DesktopLyricSettings {
            enabled: true,
            color: 0xFF12_3456,
            font_size: 999.0,
            opacity: 0.0,
            show_next: false,
            pos_x: None,
            pos_y: None,
        };
        let fixed = wild.normalized();
        assert_eq!(fixed.color, 0x0012_3456, "颜色只保留低 24 位");
        assert_eq!(fixed.font_size, LYRIC_FONT_SIZE_MAX);
        assert_eq!(fixed.opacity, LYRIC_OPACITY_MIN);
        assert!(fixed.enabled && !fixed.show_next);

        let tiny = DesktopLyricSettings {
            font_size: f32::NAN,
            opacity: f32::INFINITY,
            ..DesktopLyricSettings::default()
        }
        .normalized();
        assert_eq!(tiny.font_size, LYRIC_FONT_SIZE_MIN, "非有限字号回落到下限");
        assert_eq!(tiny.opacity, 1.0, "非有限不透明度回落到上限");
    }

    #[test]
    fn legacy_account_without_new_fields_still_deserializes() {
        // 旧版本落盘的账号记录缺少 nickname，必须能读回来
        let legacy = br#"{"userid":42,"token":"t","vip_type":1}"#;
        let account: Account = serde_json::from_slice(legacy).unwrap();
        assert_eq!(account.userid, 42);
        assert_eq!(account.token, "t");
        assert_eq!(account.vip_type, 1);
        assert_eq!(account.nickname, "");
    }
}
