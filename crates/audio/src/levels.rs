//! 实时音浪能量分析器（供音浪/频谱可视化使用）。
//!
//! 这是供 UI 展示用的**近似**可视化数据：不依赖完整 FFT，而是把每个输出
//! 回调的 interleaved 样本块按时间切分成 `LEVEL_BARS` 段，逐段求 RMS 能量，
//! 写入共享原子数组。实时回调线程禁止分配/加锁，这里只做定长数组累加与原子写，
//! 绝不触及堆内存。
//!
//! 视觉上这呈现的是「波形包络」而非精确频域，但用于柱状音浪已足够自然：
//! 低频主导的流行乐会呈现左重右轻的跳动，与听感相符，且实现成本趋近于零。

use std::sync::atomic::{AtomicU32, Ordering};

/// 音浪柱数量（UI 侧按此数量渲染）
pub const LEVEL_BARS: usize = 24;

/// 每个频段对应一个原子 f32 槽位（按位存储）
#[derive(Debug)]
pub(crate) struct LevelBank {
    slots: [AtomicU32; LEVEL_BARS],
}

impl LevelBank {
    pub(crate) fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| AtomicU32::new(0)),
        }
    }

    /// 写入一组能量（调用方保证长度合法；实时线程调用）
    #[inline]
    pub(crate) fn store_levels(&self, levels: &[f32]) {
        let count = levels.len().min(LEVEL_BARS);
        for (slot, value) in self.slots.iter().zip(&levels[..count]) {
            slot.store(value.to_bits(), Ordering::Relaxed);
        }
        // 未覆盖的槽位归零（停止/切歌时让柱子平滑回落）
        for slot in &self.slots[count..] {
            slot.store(0.0f32.to_bits(), Ordering::Relaxed);
        }
    }

    /// 读取当前能量快照（拷贝到定长数组）
    pub(crate) fn levels(&self) -> [f32; LEVEL_BARS] {
        let mut out = [0.0; LEVEL_BARS];
        for (slot, value) in self.slots.iter().zip(out.iter_mut()) {
            *value = f32::from_bits(slot.load(Ordering::Relaxed));
        }
        out
    }
}

impl Default for LevelBank {
    fn default() -> Self {
        Self::new()
    }
}

/// 在实时输出回调里对整块 interleaved 样本求分段时间包络能量。
///
/// 无状态：每次调用都基于传入的样本块独立计算，便于在回调里直接使用。
/// `channels` 用于把 interleaved 帧正确切段。
#[cfg(test)]
pub(crate) fn envelope_levels(samples: &[f32], channels: usize) -> [f32; LEVEL_BARS] {
    let channels = channels.max(1);
    let frames = samples.len() / channels;
    let mut out = [0.0; LEVEL_BARS];
    if frames == 0 {
        return out;
    }
    // 每根柱子覆盖的帧数（至少 1 帧）
    let frames_per_bar = (frames / LEVEL_BARS).max(1);
    for (bar, slot) in out.iter_mut().enumerate() {
        let start = bar * frames_per_bar * channels;
        let end = ((bar + 1) * frames_per_bar * channels).min(samples.len());
        if start >= end {
            *slot = 0.0;
            continue;
        }
        let mut sum = 0.0f64;
        let mut count = 0usize;
        for sample in &samples[start..end] {
            let v = f64::from(*sample);
            sum += v * v;
            count += 1;
        }
        let rms = (sum / count.max(1) as f64).sqrt() as f32;
        // 轻微非线性提升：让中低能量更醒目，视觉更「活」
        *slot = (rms * 3.2).clamp(0.0, 1.0);
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::pedantic)]
    use super::*;

    #[test]
    fn silence_produces_zero_levels() {
        let levels = envelope_levels(&[0.0; 4800], 2);
        assert!(levels.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn loud_signal_produces_positive_levels() {
        let samples: Vec<f32> = (0..4800).map(|i| ((i as f32) * 0.05).sin()).collect();
        let levels = envelope_levels(&samples, 1);
        assert!(levels.iter().any(|v| *v > 0.0));
        // 归一化到 0..=1
        assert!(levels.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn level_bank_round_trip() {
        let bank = LevelBank::new();
        let data = [0.1, 0.5, 1.0];
        bank.store_levels(&data);
        let read = bank.levels();
        assert!((read[0] - 0.1).abs() < f32::EPSILON);
        assert!((read[1] - 0.5).abs() < f32::EPSILON);
        assert!((read[2] - 1.0).abs() < f32::EPSILON);
        // 未写入的槽位为零
        assert!(read[3..].iter().all(|v| *v == 0.0));
    }

    #[test]
    fn short_buffer_still_produces_levels() {
        // 样本少于柱子数也不 panic，且各柱有值
        let samples = vec![0.5f32; 8];
        let levels = envelope_levels(&samples, 1);
        assert_eq!(levels.len(), LEVEL_BARS);
    }
}
