use anyhow::{Context as _, Result, anyhow};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{info, warn};

const MAX_ROLLING_CHUNKS: usize = 20; // ~15 minutes at 45s/chunk
pub const ROLLING_CHUNK_ROTATE_SECS: u64 = 45;
const DANMAKU_HISTORY_SECS: u64 = 1200; // 20 minutes

static NEXT_REPLAY_SESSION_ID: AtomicU64 = AtomicU64::new(1);

fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct ReplayChunk {
    pub path: PathBuf,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
}

/// Manages a rolling per-window disk ring buffer of remuxed `.ts` chunks
/// (zero-CPU ShadowPlay-style background capture via libmpv `stream-record`).
pub struct RollingReplayBuffer {
    dir: PathBuf,
    chunks: Vec<ReplayChunk>,
    next_chunk_idx: u64,
    paused_for_manual_rec: bool,
}

impl RollingReplayBuffer {
    pub fn new() -> Result<Self> {
        let pid = std::process::id();
        let seq = NEXT_REPLAY_SESSION_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("maclive-replay-{pid}-{seq}"));
        std::fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            chunks: Vec::new(),
            next_chunk_idx: 1,
            paused_for_manual_rec: false,
        })
    }

    pub fn is_paused_for_manual_rec(&self) -> bool {
        self.paused_for_manual_rec
    }

    pub fn set_paused_for_manual_rec(&mut self, paused: bool) {
        if paused {
            self.seal_current_chunk();
        }
        self.paused_for_manual_rec = paused;
    }

    pub fn seal_current_chunk(&mut self) {
        if let Some(last) = self.chunks.last_mut() {
            if last.end_ms.is_none() {
                last.end_ms = Some(now_unix_ms());
            }
        }
    }

    /// Starts a new rolling `.ts` chunk file, sealing the previous one and evicting old chunks.
    pub fn rotate_chunk(&mut self) -> PathBuf {
        let now = now_unix_ms();
        if let Some(last) = self.chunks.last_mut() {
            if last.end_ms.is_none() {
                last.end_ms = Some(now);
            }
        }
        let idx = self.next_chunk_idx;
        self.next_chunk_idx += 1;
        let path = self.dir.join(format!("chunk_{idx:04}.ts"));
        self.chunks.push(ReplayChunk {
            path: path.clone(),
            start_ms: now,
            end_ms: None,
        });

        while self.chunks.len() > MAX_ROLLING_CHUNKS {
            let evicted = self.chunks.remove(0);
            let _ = std::fs::remove_file(&evicted.path);
        }
        path
    }

    /// Resets all chunks (e.g. when switching to a brand new live room).
    pub fn clear(&mut self) {
        for c in self.chunks.drain(..) {
            let _ = std::fs::remove_file(&c.path);
        }
        self.next_chunk_idx = 1;
    }

    /// Returns whether the currently active chunk has reached rotation age.
    pub fn should_rotate(&self) -> bool {
        if self.paused_for_manual_rec {
            return false;
        }
        match self.chunks.last() {
            Some(c) if c.end_ms.is_none() => {
                now_unix_ms().saturating_sub(c.start_ms) >= ROLLING_CHUNK_ROTATE_SECS * 1000
            }
            _ => false,
        }
    }

    /// Approximate total seconds currently stored in valid non-empty chunks.
    pub fn buffered_secs(&self) -> f64 {
        let now = now_unix_ms();
        let mut total_ms: u64 = 0;
        for c in &self.chunks {
            if std::fs::metadata(&c.path).map(|m| m.len() > 16_384).unwrap_or(false) {
                let end = c.end_ms.unwrap_or(now);
                total_ms = total_ms.saturating_add(end.saturating_sub(c.start_ms));
            }
        }
        total_ms as f64 / 1000.0
    }

    /// Snapshots all playable chunks on disk (plus an optional active manual recording file).
    pub fn snapshot_chunks(&self, extra_recording: Option<(PathBuf, u64)>) -> Vec<ReplayChunk> {
        let now = now_unix_ms();
        let mut out: Vec<ReplayChunk> = self
            .chunks
            .iter()
            .filter(|c| std::fs::metadata(&c.path).map(|m| m.len() > 16_384).unwrap_or(false))
            .map(|c| ReplayChunk {
                path: c.path.clone(),
                start_ms: c.start_ms,
                end_ms: Some(c.end_ms.unwrap_or(now)),
            })
            .collect();

        if let Some((rec_path, rec_start_ms)) = extra_recording {
            if std::fs::metadata(&rec_path).map(|m| m.len() > 16_384).unwrap_or(false) {
                out.push(ReplayChunk {
                    path: rec_path,
                    start_ms: rec_start_ms,
                    end_ms: Some(now),
                });
            }
        }
        out
    }
}

impl Drop for RollingReplayBuffer {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[derive(Debug, Clone, Default)]
struct DanmakuBucket {
    count: u32,
    hype_weight: f32,
}

/// Real-time 1-second rolling tracker of danmaku density, hype vocabulary, and gift/SC spikes.
#[derive(Debug, Clone, Default)]
pub struct DanmakuExcitementTracker {
    buckets: BTreeMap<u64, DanmakuBucket>,
}

const HYPE_KEYWORDS_CN: &[&str] = &[
    "666", "卧槽", "牛逼", "太秀", "离谱", "绝杀", "五杀", "四杀", "三杀", "团灭", "超神",
    "反杀", "吃鸡", "翻盘", "哈哈哈", "？？？", "帅", "神了", "起飞", "炸裂", "逆天", "燃",
    "泪目", "名场面", "高能",
];

const HYPE_KEYWORDS_EN: &[&str] = &[
    "pog", "insane", "clutch", "ace", "rampage", "godlike", "wtf", "omg", "holy", "crazy",
    "goat", "vac", "no way", "clip it", "gg", "???", "lmaooo", "unbelievable", "sick",
];

impl DanmakuExcitementTracker {
    pub fn record(&mut self, text: &str, is_gift_or_sc: bool, timestamp_ms: u64) {
        let sec = (if timestamp_ms > 0 { timestamp_ms } else { now_unix_ms() }) / 1000;
        let mut weight = if is_gift_or_sc { 3.5 } else { 1.0 };
        let lower = text.to_ascii_lowercase();
        if HYPE_KEYWORDS_CN.iter().any(|kw| text.contains(kw))
            || HYPE_KEYWORDS_EN.iter().any(|kw| lower.contains(kw))
        {
            weight += 1.6;
        }
        if text.contains('!') || text.contains('！') || text.contains('?') || text.contains('？') {
            weight += 0.35;
        }
        let entry = self.buckets.entry(sec).or_default();
        entry.count = entry.count.saturating_add(1);
        entry.hype_weight += weight;

        let cutoff = sec.saturating_sub(DANMAKU_HISTORY_SECS);
        while let Some(&first_key) = self.buckets.keys().next() {
            if first_key < cutoff {
                self.buckets.remove(&first_key);
            } else {
                break;
            }
        }
    }

    pub fn clear(&mut self) {
        self.buckets.clear();
    }

    pub fn total_messages_in_range(&self, start_sec: u64, end_sec: u64) -> u32 {
        self.buckets
            .range(start_sec..=end_sec)
            .map(|(_, b)| b.count)
            .sum()
    }

    pub fn score_at(&self, unix_sec: u64) -> f32 {
        self.buckets
            .get(&unix_sec)
            .map(|b| b.hype_weight)
            .unwrap_or(0.0)
    }

    pub fn count_at(&self, unix_sec: u64) -> u32 {
        self.buckets.get(&unix_sec).map(|b| b.count).unwrap_or(0)
    }
}

#[derive(Debug, Clone)]
pub struct ChunkTimelineSpan {
    pub path: PathBuf,
    pub start_global_sec: f64,
    pub duration_sec: f64,
    pub start_unix_sec: u64,
}

#[derive(Debug, Clone)]
pub struct HighlightClip {
    pub id: usize,
    pub start_sec: f64,
    pub end_sec: f64,
    pub score: f32,
    pub selected: bool,
    pub reasons: Vec<String>,
    pub detected_events: Vec<String>,
}

impl HighlightClip {
    pub fn duration_sec(&self) -> f64 {
        (self.end_sec - self.start_sec).max(1.0)
    }
}

#[derive(Debug, Clone)]
pub struct HighlightAnalysis {
    pub spans: Vec<ChunkTimelineSpan>,
    pub total_duration_sec: f64,
    pub clips: Vec<HighlightClip>,
    pub used_apple_vision: bool,
    pub total_danmaku: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VisionJsonOutput {
    #[allow(dead_code)]
    frames: usize,
    visual_dynamics: f64,
    #[allow(dead_code)]
    peak_visual_offset: usize,
    scene_cuts: Vec<usize>,
    detected_events: Vec<String>,
}

pub fn find_ffmpeg_path() -> Option<PathBuf> {
    for candidate in [
        "/opt/homebrew/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/usr/bin/ffmpeg",
    ] {
        let p = PathBuf::from(candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(out) = Command::new("/usr/bin/which").arg("ffmpeg").output() {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
    }
    None
}

pub fn find_vision_helper_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("maclive-vision");
            if bundled.is_file() {
                return Some(bundled);
            }
        }
    }
    let dev_bin = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/maclive-vision");
    if dev_bin.is_file() {
        return Some(dev_bin);
    }
    None
}

/// Extracts 1-second RMS audio energy (0.0..1.0) directly from a `.ts` chunk via `ffmpeg` PCM pipe.
fn extract_audio_energy_per_sec(ffmpeg: &Path, chunk_path: &Path) -> Result<(Vec<f32>, f64)> {
    let output = Command::new(ffmpeg)
        .args([
            "-v",
            "fatal",
            "-fflags",
            "+discardcorrupt",
            "-i",
            &chunk_path.to_string_lossy(),
            "-vn",
            "-ac",
            "1",
            "-ar",
            "8000",
            "-f",
            "s16le",
            "pipe:1",
        ])
        .output()
        .with_context(|| format!("failed to run ffmpeg audio extraction on {}", chunk_path.display()))?;

    let bytes = output.stdout;
    if bytes.len() < 1600 {
        return Ok((Vec::new(), 0.0));
    }

    let sample_rate = 8000usize;
    let total_samples = bytes.len() / 2;
    let duration = total_samples as f64 / sample_rate as f64;
    let num_secs = (total_samples / sample_rate).max(1);
    let mut energies = Vec::with_capacity(num_secs);

    for sec in 0..num_secs {
        let start = sec * sample_rate;
        let end = ((sec + 1) * sample_rate).min(total_samples);
        let mut sum_sq: f64 = 0.0;
        for i in start..end {
            let lo = bytes[i * 2];
            let hi = bytes[i * 2 + 1];
            let sample = i16::from_le_bytes([lo, hi]) as f64 / 32768.0;
            sum_sq += sample * sample;
        }
        let rms = (sum_sq / (end - start).max(1) as f64).sqrt() as f32;
        energies.push(rms);
    }
    Ok((energies, duration))
}

fn z_scores(values: &[f32]) -> Vec<f32> {
    if values.is_empty() {
        return Vec::new();
    }
    let n = values.len() as f32;
    let mean = values.iter().sum::<f32>() / n;
    let var = values
        .iter()
        .map(|v| {
            let d = v - mean;
            d * d
        })
        .sum::<f32>()
        / n;
    let std = var.sqrt();
    if std < 1e-4 {
        return vec![0.0; values.len()];
    }
    values.iter().map(|v| (v - mean) / std).collect()
}

fn smooth_3tap(values: &[f32]) -> Vec<f32> {
    if values.len() < 3 {
        return values.to_vec();
    }
    let mut out = vec![0.0; values.len()];
    out[0] = values[0] * 0.7 + values[1] * 0.3;
    for i in 1..values.len() - 1 {
        out[i] = values[i - 1] * 0.25 + values[i] * 0.5 + values[i + 1] * 0.25;
    }
    let last = values.len() - 1;
    out[last] = values[last - 1] * 0.3 + values[last] * 0.7;
    out
}

/// Runs the 3-stage multi-modal highlight pipeline:
/// 1. Danmaku excitement curve (rate + hype keywords + gift/SC bursts)
/// 2. Audio RMS energy peaks via ffmpeg PCM stream
/// 3. Apple Silicon ANE Vision refinement (`VNGenerateImageFeaturePrintRequest` + `VNRecognizeTextRequest`)
pub fn analyze_highlights(
    chunks: &[ReplayChunk],
    danmaku: &DanmakuExcitementTracker,
) -> Result<HighlightAnalysis> {
    let ffmpeg = find_ffmpeg_path().ok_or_else(|| {
        anyhow!("未检测到 ffmpeg，请先通过 Homebrew 安装：brew install ffmpeg")
    })?;

    if chunks.is_empty() {
        return Err(anyhow!("当前缓存时长不足，请先观看 15 秒以上再尝试分析高光"));
    }

    let mut spans = Vec::new();
    let mut audio_timeline: Vec<f32> = Vec::new();
    let mut dm_timeline: Vec<f32> = Vec::new();
    let mut dm_counts: Vec<u32> = Vec::new();
    let mut global_cursor: f64 = 0.0;
    let mut total_danmaku: u32 = 0;

    for chunk in chunks {
        let (energies, dur) = extract_audio_energy_per_sec(&ffmpeg, &chunk.path)?;
        if energies.is_empty() || dur < 2.0 {
            continue;
        }
        let start_unix_sec = chunk.start_ms / 1000;
        for (i, rms) in energies.iter().enumerate() {
            let u_sec = start_unix_sec + i as u64;
            audio_timeline.push(*rms);
            dm_timeline.push(danmaku.score_at(u_sec));
            let cnt = danmaku.count_at(u_sec);
            dm_counts.push(cnt);
            total_danmaku = total_danmaku.saturating_add(cnt);
        }
        spans.push(ChunkTimelineSpan {
            path: chunk.path.clone(),
            start_global_sec: global_cursor,
            duration_sec: dur,
            start_unix_sec,
        });
        global_cursor += dur;
    }

    let total_secs = audio_timeline.len();
    if total_secs < 8 || spans.is_empty() {
        return Err(anyhow!(
            "当前有效缓存仅 {:.0} 秒，请继续观看片刻后再分析高光",
            global_cursor
        ));
    }

    let audio_smooth = smooth_3tap(&audio_timeline);
    let dm_smooth = smooth_3tap(&dm_timeline);
    let audio_z = z_scores(&audio_smooth);
    let dm_z = z_scores(&dm_smooth);

    let dm_avg_rate = total_danmaku as f32 / total_secs.max(1) as f32;
    let has_active_danmaku = total_danmaku >= 12;

    let mut fused = Vec::with_capacity(total_secs);
    for i in 0..total_secs {
        let score = if has_active_danmaku {
            0.58 * dm_z[i].max(-0.5) + 0.42 * audio_z[i].max(-0.5)
        } else {
            0.15 * dm_z[i].max(0.0) + 0.85 * audio_z[i].max(-0.5)
        };
        fused.push(score);
    }

    // Peak detection with non-maximum suppression (at least 26s between distinct peaks)
    let mut indexed: Vec<(usize, f32)> = fused.iter().copied().enumerate().collect();
    indexed.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let max_candidates = if total_secs < 45 {
        1
    } else if total_secs < 120 {
        2
    } else {
        5
    };

    let mut chosen_peaks: Vec<(usize, f32)> = Vec::new();
    for (sec, score) in indexed {
        if chosen_peaks.len() >= max_candidates {
            break;
        }
        // Require a meaningful spike unless we still have zero clips
        if !chosen_peaks.is_empty() && score < 0.75 {
            break;
        }
        let too_close = chosen_peaks
            .iter()
            .any(|(p, _)| sec.abs_diff(*p) < 26);
        if !too_close {
            chosen_peaks.push((sec, score));
        }
    }
    if chosen_peaks.is_empty() {
        chosen_peaks.push((total_secs / 2, 0.5));
    }

    // Build initial highlight windows around each peak (lead-in 12s, follow-through 10s)
    let mut raw_windows: Vec<(f64, f64, f32, Vec<String>)> = Vec::new();
    for (peak, score) in chosen_peaks {
        let win_start = (peak as f64 - 12.0).max(0.0);
        let win_end = (peak as f64 + 10.0).min(global_cursor);
        let mut reasons = Vec::new();

        let p_lo = peak.saturating_sub(3);
        let p_hi = (peak + 3).min(total_secs - 1);
        let local_dm_max = dm_counts[p_lo..=p_hi].iter().copied().max().unwrap_or(0);
        let local_dm_z = dm_z[p_lo..=p_hi]
            .iter()
            .copied()
            .fold(0.0_f32, f32::max);
        let local_audio_z = audio_z[p_lo..=p_hi]
            .iter()
            .copied()
            .fold(0.0_f32, f32::max);

        if has_active_danmaku && local_dm_z >= 1.2 && local_dm_max >= 2 {
            let mult = (local_dm_max as f32 / dm_avg_rate.max(0.4)).clamp(1.5, 25.0);
            reasons.push(format!("弹幕爆发 ×{mult:.1}"));
        }
        if local_audio_z >= 1.1 {
            reasons.push("音频/解说高能".into());
        }
        if reasons.is_empty() {
            reasons.push("高能片段".into());
        }
        raw_windows.push((win_start, win_end, score, reasons));
    }

    // Sort chronologically & merge any slightly overlapping windows
    raw_windows.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut merged: Vec<(f64, f64, f32, Vec<String>)> = Vec::new();
    for w in raw_windows {
        if let Some(prev) = merged.last_mut() {
            if w.0 <= prev.1 + 2.0 {
                prev.1 = prev.1.max(w.1);
                prev.2 = prev.2.max(w.2);
                for r in w.3 {
                    if !prev.3.contains(&r) {
                        prev.3.push(r);
                    }
                }
                continue;
            }
        }
        merged.push(w);
    }

    // Stage 3: Apple Silicon ANE Vision refinement (neural feature print + OCR kill-feed detection)
    let vision_bin = find_vision_helper_path();
    let mut used_apple_vision = false;
    let mut clips = Vec::new();

    for (idx, (mut start_sec, mut end_sec, mut score, mut reasons)) in merged.into_iter().enumerate() {
        let mut detected_events = Vec::new();
        if let Some(vbin) = &vision_bin {
            if let Ok(vres) = refine_window_with_apple_vision(
                &ffmpeg,
                vbin,
                &spans,
                start_sec,
                end_sec,
            ) {
                used_apple_vision = true;
                score += (vres.visual_dynamics as f32) * 1.35;
                if !vres.detected_events.is_empty() {
                    score += (vres.detected_events.len() as f32) * 1.25;
                    detected_events = vres.detected_events;
                    reasons.push(format!("画面事件: {}", detected_events.join("/")));
                } else if vres.visual_dynamics >= 0.42 {
                    reasons.push("ANE 视觉高能".into());
                }

                // Snap edges to nearby neural scene cuts (within 4s of boundary) for clean edits
                let win_len = (end_sec - start_sec).round() as usize;
                let mut snapped = false;
                if let Some(&cut_in) = vres.scene_cuts.iter().find(|&&c| c >= 1 && c <= 4) {
                    if end_sec - (start_sec + cut_in as f64) >= 10.0 {
                        start_sec += cut_in as f64;
                        snapped = true;
                    }
                }
                if let Some(&cut_out) = vres
                    .scene_cuts
                    .iter()
                    .rev()
                    .find(|&&c| win_len > c + 1 && win_len - c <= 4)
                {
                    let candidate_end = start_sec + cut_out as f64;
                    if candidate_end - start_sec >= 10.0 && candidate_end <= end_sec {
                        end_sec = candidate_end;
                        snapped = true;
                    }
                }
                if snapped {
                    reasons.push("切点已对齐".into());
                }
            }
        }

        clips.push(HighlightClip {
            id: idx + 1,
            start_sec,
            end_sec,
            score,
            selected: true,
            reasons,
            detected_events,
        });
    }

    info!(
        total_secs = total_secs,
        clips = clips.len(),
        apple_vision = used_apple_vision,
        "completed highlight analysis"
    );

    Ok(HighlightAnalysis {
        spans,
        total_duration_sec: global_cursor,
        clips,
        used_apple_vision,
        total_danmaku,
    })
}

fn refine_window_with_apple_vision(
    ffmpeg: &Path,
    vision_bin: &Path,
    spans: &[ChunkTimelineSpan],
    start_sec: f64,
    end_sec: f64,
) -> Result<VisionJsonOutput> {
    let tmp_dir = std::env::temp_dir().join(format!(
        "maclive-vision-{}-{}",
        std::process::id(),
        now_unix_ms()
    ));
    std::fs::create_dir_all(&tmp_dir)?;

    let res = (|| -> Result<VisionJsonOutput> {
        let clip_ts = tmp_dir.join("probe.ts");
        cut_global_range_to_ts(ffmpeg, spans, start_sec, end_sec, &clip_ts)?;

        let frame_pattern = tmp_dir.join("frame_%04d.jpg");
        let out = Command::new(ffmpeg)
            .args([
                "-v",
                "fatal",
                "-fflags",
                "+discardcorrupt",
                "-hwaccel",
                "videotoolbox",
                "-i",
                &clip_ts.to_string_lossy(),
                "-vf",
                "fps=1,scale=480:-2",
                "-q:v",
                "6",
                &frame_pattern.to_string_lossy(),
            ])
            .output()?;
        if !out.status.success() {
            return Err(anyhow!(
                "ffmpeg frame extraction failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }

        let out = Command::new(vision_bin).arg(&tmp_dir).output()?;
        if !out.status.success() {
            return Err(anyhow!("maclive-vision exited non-zero"));
        }
        let parsed: VisionJsonOutput = serde_json::from_slice(&out.stdout)?;
        Ok(parsed)
    })();

    let _ = std::fs::remove_dir_all(&tmp_dir);
    res
}

/// Cuts a `[start_sec, end_sec]` range across one or more chunk spans into a single `.ts` clip.
fn cut_global_range_to_ts(
    ffmpeg: &Path,
    spans: &[ChunkTimelineSpan],
    start_sec: f64,
    end_sec: f64,
    output_ts: &Path,
) -> Result<()> {
    let mut parts: Vec<PathBuf> = Vec::new();
    let parent = output_ts.parent().unwrap_or_else(|| Path::new("/tmp"));

    for (i, span) in spans.iter().enumerate() {
        let span_end = span.start_global_sec + span.duration_sec;
        if span_end <= start_sec || span.start_global_sec >= end_sec {
            continue;
        }
        let local_start = (start_sec - span.start_global_sec).max(0.0);
        let local_end = (end_sec - span.start_global_sec).min(span.duration_sec);
        let dur = (local_end - local_start).max(0.5);

        let part_path = parent.join(format!(
            "part_{}_{i}.ts",
            output_ts
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("clip")
        ));
        let out = Command::new(ffmpeg)
            .args([
                "-v",
                "fatal",
                "-y",
                "-fflags",
                "+discardcorrupt+genpts",
                "-ss",
                &format!("{local_start:.2}"),
                "-i",
                &span.path.to_string_lossy(),
                "-t",
                &format!("{dur:.2}"),
                "-c",
                "copy",
                "-avoid_negative_ts",
                "make_zero",
                "-f",
                "mpegts",
                &part_path.to_string_lossy(),
            ])
            .output()?;
        if out.status.success()
            && std::fs::metadata(&part_path)
                .map(|m| m.len() > 2048)
                .unwrap_or(false)
        {
            parts.push(part_path);
        }
    }

    if parts.is_empty() {
        return Err(anyhow!("切片范围内没有有效视频数据"));
    }

    if parts.len() == 1 {
        std::fs::rename(&parts[0], output_ts)?;
        return Ok(());
    }

    let list_file = parent.join(format!(
        "list_{}.txt",
        output_ts
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("clip")
    ));
    let list_body: String = parts
        .iter()
        .map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''")))
        .collect();
    std::fs::write(&list_file, list_body)?;

    let out = Command::new(ffmpeg)
        .args([
            "-v",
            "fatal",
            "-y",
            "-fflags",
            "+discardcorrupt+genpts",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            &list_file.to_string_lossy(),
            "-c",
            "copy",
            "-f",
            "mpegts",
            &output_ts.to_string_lossy(),
        ])
        .output()?;

    for p in &parts {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_file(&list_file);

    if !out.status.success() {
        return Err(anyhow!("拼接片段失败"));
    }
    Ok(())
}

fn remux_or_hwencode_to_mp4(ffmpeg: &Path, input_list: &Path, output_mp4: &Path) -> Result<()> {
    // Primary path: Apple Silicon VideoToolbox hardware encode with clean IDR keyframe at t=0
    // so mid-GOP MPEG-TS slices never produce `non-existing PPS` or frozen leading frames.
    let vt_out = Command::new(ffmpeg)
        .args([
            "-v",
            "fatal",
            "-y",
            "-fflags",
            "+discardcorrupt+genpts",
            "-hwaccel",
            "videotoolbox",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            &input_list.to_string_lossy(),
            "-c:v",
            "h264_videotoolbox",
            "-allow_sw",
            "1",
            "-b:v",
            "8000k",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-movflags",
            "+faststart",
            &output_mp4.to_string_lossy(),
        ])
        .output()?;

    if vt_out.status.success()
        && std::fs::metadata(output_mp4)
            .map(|m| m.len() > 8192)
            .unwrap_or(false)
    {
        return Ok(());
    }

    // Fallback: lossless stream copy remux
    warn!(
        stderr = %String::from_utf8_lossy(&vt_out.stderr).trim(),
        "VideoToolbox export failed; falling back to lossless remux"
    );
    let copy_out = Command::new(ffmpeg)
        .args([
            "-v",
            "fatal",
            "-y",
            "-fflags",
            "+discardcorrupt+genpts",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
            &input_list.to_string_lossy(),
            "-c",
            "copy",
            "-bsf:a",
            "aac_adtstoasc",
            "-movflags",
            "+faststart",
            &output_mp4.to_string_lossy(),
        ])
        .output()?;

    if !copy_out.status.success() {
        return Err(anyhow!(
            "导出 MP4 失败: {}",
            String::from_utf8_lossy(&copy_out.stderr).trim()
        ));
    }
    Ok(())
}

/// Instant ShadowPlay-style clip: saves the most recent `seconds` (e.g. 60s) from the rolling buffer.
pub fn export_instant_replay(
    chunks: &[ReplayChunk],
    seconds: f64,
    output_mp4: &Path,
) -> Result<PathBuf> {
    let ffmpeg = find_ffmpeg_path().ok_or_else(|| {
        anyhow!("未检测到 ffmpeg，请先通过 Homebrew 安装：brew install ffmpeg")
    })?;

    let mut spans = Vec::new();
    let mut cursor = 0.0;
    for c in chunks {
        let (_, dur) = extract_audio_energy_per_sec(&ffmpeg, &c.path)?;
        if dur < 1.0 {
            continue;
        }
        spans.push(ChunkTimelineSpan {
            path: c.path.clone(),
            start_global_sec: cursor,
            duration_sec: dur,
            start_unix_sec: c.start_ms / 1000,
        });
        cursor += dur;
    }
    if cursor < 2.0 || spans.is_empty() {
        return Err(anyhow!("当前缓存不足，请先观看几秒后再保存瞬间回放"));
    }

    let start_sec = (cursor - seconds.max(5.0)).max(0.0);
    export_selected_ranges(&ffmpeg, &spans, &[(start_sec, cursor)], output_mp4)?;
    Ok(output_mp4.to_path_buf())
}

/// Compiles all selected highlight clips into one clean MP4 highlight montage.
pub fn export_highlight_compilation(
    analysis: &HighlightAnalysis,
    output_mp4: &Path,
) -> Result<PathBuf> {
    let ffmpeg = find_ffmpeg_path().ok_or_else(|| {
        anyhow!("未检测到 ffmpeg，请先通过 Homebrew 安装：brew install ffmpeg")
    })?;
    let ranges: Vec<(f64, f64)> = analysis
        .clips
        .iter()
        .filter(|c| c.selected)
        .map(|c| (c.start_sec, c.end_sec))
        .collect();
    if ranges.is_empty() {
        return Err(anyhow!("请至少勾选一个高光片段"));
    }
    export_selected_ranges(&ffmpeg, &analysis.spans, &ranges, output_mp4)?;
    Ok(output_mp4.to_path_buf())
}

fn export_selected_ranges(
    ffmpeg: &Path,
    spans: &[ChunkTimelineSpan],
    ranges: &[(f64, f64)],
    output_mp4: &Path,
) -> Result<()> {
    if let Some(parent) = output_mp4.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let work_dir = std::env::temp_dir().join(format!(
        "maclive-export-{}-{}",
        std::process::id(),
        now_unix_ms()
    ));
    std::fs::create_dir_all(&work_dir)?;

    let res = (|| -> Result<()> {
        let mut clip_files = Vec::new();
        for (idx, &(start, end)) in ranges.iter().enumerate() {
            let clip_ts = work_dir.join(format!("clip_{idx:02}.ts"));
            cut_global_range_to_ts(ffmpeg, spans, start, end, &clip_ts)?;
            clip_files.push(clip_ts);
        }

        let concat_list = work_dir.join("concat.txt");
        let list_body: String = clip_files
            .iter()
            .map(|p| format!("file '{}'\n", p.to_string_lossy().replace('\'', "'\\''")))
            .collect();
        std::fs::write(&concat_list, list_body)?;

        remux_or_hwencode_to_mp4(ffmpeg, &concat_list, output_mp4)?;
        Ok(())
    })();

    let _ = std::fs::remove_dir_all(&work_dir);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn danmaku_tracker_detects_hype_spike_zscore() {
        let mut tracker = DanmakuExcitementTracker::default();
        let base_sec = 1_700_000_000u64;
        for s in 0..60u64 {
            tracker.record("正常弹幕", false, (base_sec + s) * 1000);
        }
        // Inject a huge clutch burst at t=30..32
        for s in 30..=32u64 {
            for _ in 0..12 {
                tracker.record("卧槽 666666 牛逼！！", false, (base_sec + s) * 1000);
            }
        }
        let series: Vec<f32> = (0..60).map(|s| tracker.score_at(base_sec + s)).collect();
        let z = z_scores(&smooth_3tap(&series));
        assert!(z[31] > 3.0, "expected strong z-score spike at t=31, got {}", z[31]);
        assert!(z[10] < 0.0, "baseline should be below mean");
    }
}
