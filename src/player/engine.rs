use crate::api;
use crate::config::{self, Config};
use crate::lastfm::{self, PendingScrobble, ScrobbleTracker};
use crate::player::decoder::{self, SymphoniaSource};
use crate::player::ipc::{
    cleanup_runtime_files, write_daemon_info, DaemonInfo, DaemonRequest, DaemonResponse,
    PlayerSnapshot, DAEMON_VERSION,
};
use crate::player::queue::{self, QueueItem};
use anyhow::{anyhow, Context, Result};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tidalrs::AudioQuality;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, Mutex};

const MAX_CONSECUTIVE_SKIP_ERRORS: usize = 3;

// ============================================================================
// Native Cross-Platform Audio Output (Windows WASAPI / Linux ALSA/Pulse/PipeWire)
// via rodio + Direct Symphonia Decoding
// ============================================================================

mod backend {
    use super::*;
    use rodio::{OutputStream, Sink, Source};
    use std::io::{Read, Seek};
    use tokio::sync::oneshot;

    pub struct AudioHandle {
        cmd_tx: std::sync::mpsc::Sender<AudioCmd>,
    }

    enum AudioCmd {
        StartDecoded {
            generation: u64,
            source: Box<dyn Source<Item = f32> + Send>,
            start_paused: bool,
            volume: u8,
        },
        SetGeneration(u64),
        Pause,
        Resume,
        SetVolume(u8),
        SeekAbsolute(f64, oneshot::Sender<Result<()>>),
        SeekRelative(f64, oneshot::Sender<Result<()>>),
        StopTrack,
        Poll(oneshot::Sender<BackendPoll>),
        Shutdown,
    }

    #[derive(Debug, Clone, Copy, Default)]
    pub struct BackendPoll {
        pub generation: u64,
        pub position_secs: f64,
        pub track_finished: bool,
    }

    impl AudioHandle {
        pub fn start() -> Result<Self> {
            let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<AudioCmd>();
            let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<()>>();

            std::thread::Builder::new()
                .name("termitide-audio".into())
                .spawn(move || {
                    let output = OutputStream::try_default()
                        .context("opening default system audio output device");
                    let (_stream, stream_handle) = match output {
                        Ok(pair) => {
                            let _ = init_tx.send(Ok(()));
                            pair
                        }
                        Err(e) => {
                            let _ = init_tx.send(Err(e));
                            return;
                        }
                    };

                    let mut sink: Option<Sink> = None;
                    let mut active_gen: u64 = 0;
                    let mut track_loaded = false;

                    while let Ok(cmd) = cmd_rx.recv() {
                        match cmd {
                            AudioCmd::SetGeneration(g) => {
                                active_gen = g;
                                if let Some(s) = sink.take() {
                                    s.stop();
                                }
                                track_loaded = false;
                            }
                            AudioCmd::StartDecoded {
                                generation,
                                source,
                                start_paused,
                                volume,
                            } => {
                                if generation != active_gen {
                                    continue;
                                }
                                let volume_level = volume.min(100);
                                if let Some(s) = sink.take() {
                                    s.stop();
                                }
                                if let Ok(new_sink) = Sink::try_new(&stream_handle) {
                                    new_sink.set_volume(volume_level as f32 / 100.0);
                                    if start_paused {
                                        new_sink.pause();
                                    }
                                    new_sink.append(source);
                                    if !start_paused {
                                        new_sink.play();
                                    }
                                    sink = Some(new_sink);
                                    track_loaded = true;
                                }
                            }
                            AudioCmd::Pause => {
                                if let Some(s) = &sink {
                                    s.pause();
                                }
                            }
                            AudioCmd::Resume => {
                                if let Some(s) = &sink {
                                    s.play();
                                }
                            }
                            AudioCmd::SetVolume(level) => {
                                let volume_level = level.min(100);
                                if let Some(s) = &sink {
                                    s.set_volume(volume_level as f32 / 100.0);
                                }
                            }
                            AudioCmd::SeekAbsolute(pos, reply) => {
                                let res = if let Some(s) = &sink {
                                    s.try_seek(Duration::from_secs_f64(pos.max(0.0)))
                                        .map_err(|e| {
                                            anyhow!("seek not supported for this stream: {e:?}")
                                        })
                                } else {
                                    Ok(())
                                };
                                let _ = reply.send(res);
                            }
                            AudioCmd::SeekRelative(delta, reply) => {
                                let res = if let Some(s) = &sink {
                                    let target = (s.get_pos().as_secs_f64() + delta).max(0.0);
                                    s.try_seek(Duration::from_secs_f64(target)).map_err(|e| {
                                        anyhow!("seek not supported for this stream: {e:?}")
                                    })
                                } else {
                                    Ok(())
                                };
                                let _ = reply.send(res);
                            }
                            AudioCmd::StopTrack => {
                                if let Some(s) = sink.take() {
                                    s.stop();
                                }
                                track_loaded = false;
                            }
                            AudioCmd::Poll(reply) => {
                                // Idempotent poll: never clear `track_loaded` here, because
                                // `DaemonState::snapshot()` (Status requests from the TUI/CLI)
                                // also polls the audio thread and must not consume the
                                // track-finished signal before the auto-advance watcher sees it.
                                let poll = if let Some(s) = &sink {
                                    BackendPoll {
                                        generation: active_gen,
                                        position_secs: s.get_pos().as_secs_f64(),
                                        track_finished: track_loaded && s.empty(),
                                    }
                                } else {
                                    BackendPoll {
                                        generation: active_gen,
                                        position_secs: 0.0,
                                        track_finished: false,
                                    }
                                };
                                let _ = reply.send(poll);
                            }
                            AudioCmd::Shutdown => {
                                if let Some(s) = sink.take() {
                                    s.stop();
                                }
                                break;
                            }
                        }
                    }
                })?;

            init_rx
                .recv()
                .context("audio thread exited before initialization")??;
            Ok(Self { cmd_tx })
        }

        /// Headless audio handle for unit tests in environments without a soundcard.
        #[cfg(test)]
        pub fn start_dummy() -> Self {
            Self::start_dummy_with_finish_flag(Arc::new(std::sync::atomic::AtomicBool::new(false)))
        }

        #[cfg(test)]
        pub fn start_dummy_with_finish_flag(finished: Arc<std::sync::atomic::AtomicBool>) -> Self {
            use std::sync::atomic::Ordering;
            let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<AudioCmd>();
            std::thread::spawn(move || {
                let mut active_gen: u64 = 0;
                let mut track_loaded = true;
                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        AudioCmd::SetGeneration(g) => {
                            active_gen = g;
                            track_loaded = false;
                        }
                        AudioCmd::StopTrack => {
                            track_loaded = false;
                        }
                        AudioCmd::Poll(reply) => {
                            let _ = reply.send(BackendPoll {
                                generation: active_gen,
                                position_secs: 0.0,
                                track_finished: track_loaded && finished.load(Ordering::SeqCst),
                            });
                        }
                        AudioCmd::SeekAbsolute(_, reply) | AudioCmd::SeekRelative(_, reply) => {
                            let _ = reply.send(Ok(()));
                        }
                        AudioCmd::Shutdown => break,
                        _ => {}
                    }
                }
            });
            Self { cmd_tx }
        }

        pub fn set_generation(&self, generation: u64) {
            let _ = self.cmd_tx.send(AudioCmd::SetGeneration(generation));
        }

        pub fn start_reader<R>(
            &self,
            generation: u64,
            reader: R,
            byte_len: Option<u64>,
            ext_hint: Option<&'static str>,
            start_paused: bool,
            volume: u8,
        ) -> Result<(Option<u32>, u32, &'static str, Option<Duration>)>
        where
            R: Read + Seek + Send + Sync + 'static,
        {
            let source = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                SymphoniaSource::new(reader, byte_len, ext_hint)
            })) {
                Ok(res) => res?,
                Err(payload) => {
                    let msg = payload
                        .downcast_ref::<&str>()
                        .copied()
                        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                        .unwrap_or("unknown decoder panic");
                    return Err(anyhow!("decoder error: {msg}"));
                }
            };
            let bits = source.bits_per_sample();
            let rate = source.sample_rate();
            let codec = source.codec_name();
            let duration = source.total_duration();
            let _ = self.cmd_tx.send(AudioCmd::StartDecoded {
                generation,
                source: Box::new(source),
                start_paused,
                volume,
            });
            Ok((bits, rate, codec, duration))
        }

        pub fn pause(&self) {
            let _ = self.cmd_tx.send(AudioCmd::Pause);
        }

        pub fn resume(&self) {
            let _ = self.cmd_tx.send(AudioCmd::Resume);
        }

        pub fn set_volume(&self, level: u8) {
            let _ = self.cmd_tx.send(AudioCmd::SetVolume(level));
        }

        pub async fn seek_absolute(&self, pos: f64) -> Result<()> {
            let (tx, rx) = oneshot::channel();
            let _ = self.cmd_tx.send(AudioCmd::SeekAbsolute(pos, tx));
            rx.await.unwrap_or(Ok(()))
        }

        pub async fn seek_relative(&self, delta: f64) -> Result<()> {
            let (tx, rx) = oneshot::channel();
            let _ = self.cmd_tx.send(AudioCmd::SeekRelative(delta, tx));
            rx.await.unwrap_or(Ok(()))
        }

        pub fn stop_track(&self) {
            let _ = self.cmd_tx.send(AudioCmd::StopTrack);
        }

        pub async fn poll(&self) -> BackendPoll {
            let (tx, rx) = oneshot::channel();
            let _ = self.cmd_tx.send(AudioCmd::Poll(tx));
            rx.await.unwrap_or_default()
        }

        pub fn shutdown(&self) {
            let _ = self.cmd_tx.send(AudioCmd::Shutdown);
        }
    }
}

// ============================================================================
// Daemon State & Loopback JSON-Line Server
// ============================================================================

struct DaemonState {
    config: Config,
    audio: Arc<backend::AudioHandle>,
    queue: Vec<QueueItem>,
    unshuffled_queue: Option<Vec<QueueItem>>,
    shuffle: bool,
    current_index: Option<usize>,
    quality: AudioQuality,
    volume: u8,
    paused: bool,
    buffering: bool,
    generation: u64,
    consecutive_errors: usize,
    last_error: Option<String>,
    scrobbler: Option<ScrobbleTracker>,
    bit_depth: Option<u32>,
    sample_rate: Option<u32>,
    codec: Option<String>,
    bitrate_kbps: Option<u32>,
}

impl DaemonState {
    fn new(config: Config, audio: Arc<backend::AudioHandle>) -> Self {
        Self {
            config,
            audio,
            queue: Vec::new(),
            unshuffled_queue: None,
            shuffle: false,
            current_index: None,
            quality: AudioQuality::HiResLossless,
            volume: 100,
            paused: true,
            buffering: false,
            generation: 0,
            consecutive_errors: 0,
            last_error: None,
            scrobbler: None,
            bit_depth: None,
            sample_rate: None,
            codec: None,
            bitrate_kbps: None,
        }
    }

    /// Enable shuffle: preserves original order in `unshuffled_queue`, keeps the
    /// currently playing track at index 0, and Fisher-Yates shuffles all other tracks.
    fn apply_shuffle(&mut self) {
        if self.unshuffled_queue.is_none() {
            self.unshuffled_queue = Some(self.queue.clone());
        }
        self.shuffle = true;
        if self.queue.len() <= 1 {
            return;
        }
        if let Some(cur) = self.current_index.filter(|&i| i < self.queue.len()) {
            let current = self.queue.remove(cur);
            fastrand::shuffle(&mut self.queue);
            self.queue.insert(0, current);
            self.current_index = Some(0);
        } else {
            fastrand::shuffle(&mut self.queue);
        }
        let _ = queue::save(&self.queue);
    }

    /// Disable shuffle: restores original queue order and keeps `current_index`
    /// pointing to the currently playing track without interrupting playback.
    fn disable_shuffle(&mut self) {
        self.shuffle = false;
        let current_track_id = self
            .current_index
            .and_then(|i| self.queue.get(i))
            .map(|t| t.track_id);
        if let Some(orig) = self.unshuffled_queue.take() {
            self.queue = orig;
            if let Some(tid) = current_track_id {
                self.current_index = self.queue.iter().position(|t| t.track_id == tid);
            }
            let _ = queue::save(&self.queue);
        }
    }

    async fn snapshot(&self) -> PlayerSnapshot {
        let poll = self.audio.poll().await;
        let duration_secs = self
            .current_index
            .and_then(|i| self.queue.get(i))
            .map(|t| t.duration as f64)
            .unwrap_or(0.0);
        let lastfm_enabled = lastfm::load_session()
            .ok()
            .flatten()
            .map(|s| s.enabled)
            .unwrap_or(false);

        PlayerSnapshot {
            running: true,
            paused: self.paused,
            buffering: self.buffering,
            position_secs: if self.buffering {
                0.0
            } else {
                poll.position_secs
            },
            duration_secs,
            volume: self.volume,
            queue_index: self.current_index,
            queue: self.queue.clone(),
            last_error: self.last_error.clone(),
            shuffle: self.shuffle,
            lastfm_enabled,
            lastfm_scrobbled: self.scrobbler.as_ref().map(|t| t.scrobbled).unwrap_or(false),
            lastfm_pending: lastfm::pending_count(),
            bit_depth: self.bit_depth,
            sample_rate: self.sample_rate,
            codec: self.codec.clone(),
            bitrate_kbps: self.bitrate_kbps,
        }
    }
}

fn spawn_lastfm_now_playing(track: QueueItem) {
    tokio::spawn(async move {
        let Ok(Some(session)) = lastfm::load_session() else {
            return;
        };
        if !session.enabled {
            return;
        }
        if let Err(e) = lastfm::update_now_playing(&session, &track).await {
            log_daemon_error(&format!(
                "lastfm updateNowPlaying failed for \"{}\": {e:#}",
                track.title
            ));
        }
        if lastfm::pending_count() > 0 {
            if let Err(e) = lastfm::flush_pending(&session).await {
                log_daemon_error(&format!("lastfm flush_pending failed: {e:#}"));
            }
        }
    });
}

fn spawn_lastfm_scrobble(item: PendingScrobble) {
    tokio::spawn(async move {
        let Ok(Some(session)) = lastfm::load_session() else {
            return;
        };
        if !session.enabled {
            return;
        }
        match lastfm::scrobble_or_queue(&session, item.clone()).await {
            Ok(true) => {}
            Ok(false) => {
                log_daemon_error(&format!(
                    "lastfm scrobble queued offline for \"{}\"",
                    item.track
                ));
            }
            Err(e) => {
                log_daemon_error(&format!(
                    "lastfm scrobble failed for \"{}\": {e:#}",
                    item.track
                ));
            }
        }
    });
}

fn spawn_load_track(state: Arc<Mutex<DaemonState>>, index: usize) {
    tokio::spawn(async move {
        let (generation, track, quality, config, audio) = {
            let mut s = state.lock().await;
            let Some(track) = s.queue.get(index).cloned() else {
                s.current_index = None;
                s.paused = true;
                s.buffering = false;
                s.scrobbler = None;
                s.bit_depth = None;
                s.sample_rate = None;
                s.codec = None;
                s.bitrate_kbps = None;
                s.audio.stop_track();
                return;
            };
            s.generation = s.generation.wrapping_add(1);
            let generation = s.generation;
            s.current_index = Some(index);
            s.paused = false;
            s.buffering = true;
            s.last_error = None;
            s.scrobbler = None;
            s.bit_depth = None;
            s.sample_rate = None;
            s.codec = None;
            s.bitrate_kbps = None;
            s.audio.set_generation(generation);
            (
                generation,
                track,
                s.quality,
                s.config.clone(),
                Arc::clone(&s.audio),
            )
        };

        let result = resolve_and_decode(
            &config,
            track.track_id,
            track.duration,
            quality,
            generation,
            &state,
            audio,
        )
        .await;

        let mut s = state.lock().await;
        if s.generation != generation {
            return;
        }
        s.buffering = false;
        match result {
            Ok(()) => {
                s.consecutive_errors = 0;
                s.scrobbler = Some(ScrobbleTracker::new(track.clone()));
                drop(s);
                spawn_lastfm_now_playing(track);
            }
            Err(e) => {
                s.consecutive_errors += 1;
                s.last_error = Some(format!("Failed to play \"{}\": {e:#}", track.title));
                if s.consecutive_errors < MAX_CONSECUTIVE_SKIP_ERRORS
                    && index + 1 < s.queue.len()
                {
                    drop(s);
                    spawn_load_track(state, index + 1);
                } else {
                    s.paused = true;
                }
            }
        }
    });
}

fn log_daemon_error(msg: &str) {
    if let Ok(dir) = config::runtime_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("daemon.log");
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            use std::io::Write;
            let _ = writeln!(f, "[v{}] {msg}", DAEMON_VERSION);
        }
    }
}

async fn download_audio_bytes(
    url: &str,
    generation: u64,
    state: &Arc<Mutex<DaemonState>>,
) -> Result<Option<Vec<u8>>> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .user_agent(concat!("termitide/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("creating audio HTTP client")?;

    let mut resp = http
        .get(url)
        .send()
        .await
        .context("requesting TIDAL audio stream")?
        .error_for_status()
        .context("TIDAL CDN returned error status")?;

    let expected = resp.content_length().unwrap_or(0) as usize;
    let mut buf = Vec::with_capacity(expected.min(64 * 1024 * 1024));

    while let Some(chunk) = resp
        .chunk()
        .await
        .context("reading TIDAL audio stream chunk")?
    {
        if state.lock().await.generation != generation {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk);
    }

    if buf.is_empty() {
        anyhow::bail!("TIDAL returned an empty audio stream");
    }
    Ok(Some(buf))
}

async fn download_dash_audio_bytes(
    init_url: &str,
    segment_urls: &[String],
    generation: u64,
    state: &Arc<Mutex<DaemonState>>,
) -> Result<Option<Vec<u8>>> {
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(90))
        .user_agent(concat!("termitide/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("creating DASH HTTP client")?;

    // 1. Download fMP4 initialization segment (`ftyp` + `moov` with FLAC/AAC config).
    let init_bytes = http
        .get(init_url)
        .send()
        .await
        .context("requesting DASH init segment")?
        .error_for_status()
        .context("DASH init segment returned error status")?
        .bytes()
        .await
        .context("reading DASH init segment")?;

    if state.lock().await.generation != generation {
        return Ok(None);
    }

    let mut combined = Vec::with_capacity(init_bytes.len() + segment_urls.len() * 256 * 1024);
    combined.extend_from_slice(&init_bytes);

    // 2. Download media segments (`moof` + `mdat`) in concurrent batches of 6,
    //    preserving exact segment order and checking for skip/cancel between batches.
    const BATCH_SIZE: usize = 6;
    for chunk in segment_urls.chunks(BATCH_SIZE) {
        if state.lock().await.generation != generation {
            return Ok(None);
        }

        let mut join_set = tokio::task::JoinSet::new();
        for (idx, seg_url) in chunk.iter().enumerate() {
            let client = http.clone();
            let url = seg_url.clone();
            join_set.spawn(async move {
                let bytes = client
                    .get(&url)
                    .send()
                    .await
                    .with_context(|| format!("requesting DASH segment {idx}"))?
                    .error_for_status()
                    .with_context(|| format!("DASH segment {idx} returned error status"))?
                    .bytes()
                    .await
                    .with_context(|| format!("reading DASH segment {idx}"))?
                    .to_vec();
                Ok::<(usize, Vec<u8>), anyhow::Error>((idx, bytes))
            });
        }

        let mut ordered: Vec<Option<Vec<u8>>> = vec![None; chunk.len()];
        while let Some(joined) = join_set.join_next().await {
            let (idx, bytes) = joined.context("DASH segment worker panicked")??;
            ordered[idx] = Some(bytes);
        }

        if state.lock().await.generation != generation {
            return Ok(None);
        }

        for seg in ordered.into_iter().flatten() {
            combined.extend_from_slice(&seg);
        }
    }

    if combined.is_empty() {
        anyhow::bail!("TIDAL DASH manifest produced an empty audio stream");
    }
    Ok(Some(combined))
}

async fn start_decoded_bytes(
    bytes: Vec<u8>,
    ext_hint: Option<&'static str>,
    manifest_bits: Option<u32>,
    manifest_rate: Option<u32>,
    manifest_bandwidth_bps: Option<u64>,
    track_duration_secs: u32,
    generation: u64,
    state: &Arc<Mutex<DaemonState>>,
    audio: &Arc<backend::AudioHandle>,
) -> Result<()> {
    let total_bytes = bytes.len() as u64;
    let byte_len = Some(total_bytes);
    let (start_paused, volume, stale) = {
        let s = state.lock().await;
        (s.paused, s.volume, s.generation != generation)
    };
    if stale {
        return Ok(());
    }

    let audio_clone = Arc::clone(audio);
    let (decoded_bits, decoded_rate, decoded_codec, decoded_duration) =
        tokio::task::spawn_blocking(move || {
            let cursor = std::io::Cursor::new(bytes);
            audio_clone.start_reader(
                generation,
                cursor,
                byte_len,
                ext_hint,
                start_paused,
                volume,
            )
        })
        .await
        .map_err(|e| anyhow!("decode worker error: {e}"))??;

    // Compute true average stream bitrate (kbps) from exact downloaded bytes / duration,
    // falling back to the DASH manifest's nominal bandwidth attribute if duration is unknown.
    let dur_secs = decoded_duration
        .map(|d| d.as_secs_f64())
        .filter(|&s| s >= 1.0)
        .or_else(|| (track_duration_secs > 0).then_some(track_duration_secs as f64));
    let computed_kbps = dur_secs
        .map(|secs| ((total_bytes as f64 * 8.0) / secs / 1000.0).round() as u32)
        .filter(|&k| k > 0)
        .or_else(|| {
            manifest_bandwidth_bps
                .map(|bps| (bps / 1000) as u32)
                .filter(|&k| k > 0)
        });

    let mut s = state.lock().await;
    if s.generation == generation {
        s.bit_depth = decoded_bits.or(manifest_bits);
        s.sample_rate = if decoded_rate > 0 {
            Some(decoded_rate)
        } else {
            manifest_rate
        };
        s.codec = Some(decoded_codec.to_string());
        s.bitrate_kbps = computed_kbps;
    }
    Ok(())
}

async fn resolve_and_decode(
    config: &Config,
    track_id: u64,
    track_duration_secs: u32,
    preferred_quality: AudioQuality,
    generation: u64,
    state: &Arc<Mutex<DaemonState>>,
    audio: Arc<backend::AudioHandle>,
) -> Result<()> {
    let client = api::authenticated_client(config)?;

    // Graceful quality fallback so Hi-Res / Lossless tracks that only offer lower
    // tiers still play seamlessly without external tools.
    let candidates: Vec<AudioQuality> = match preferred_quality {
        AudioQuality::HiResLossless => vec![
            AudioQuality::HiResLossless,
            AudioQuality::Lossless,
            AudioQuality::High,
        ],
        AudioQuality::Lossless => vec![AudioQuality::Lossless, AudioQuality::High],
        AudioQuality::High => vec![AudioQuality::High, AudioQuality::Low],
        AudioQuality::Low => vec![AudioQuality::Low],
    };

    let mut last_err = None;
    for q in candidates {
        // 1. Primary path: `/tracks/{id}/playbackinfopostpaywall` (lenient parser) supports
        //    both MPEG-DASH HiRes FLAC (up to 24-bit / 192 kHz) and direct BTS FLAC/AAC.
        match api::fetch_playback_info(config, &client, track_id, q).await {
            Ok(info) => {
                // Guard against silent downgrade: if we requested HI_RES_LOSSLESS and TIDAL
                // silently returned a lossy tier (HIGH/LOW AAC), try LOSSLESS (16-bit FLAC)
                // next before settling for lossy audio!
                if q == AudioQuality::HiResLossless {
                    if let Some(returned @ (AudioQuality::High | AudioQuality::Low)) =
                        info.quality_tier()
                    {
                        log_daemon_error(&format!(
                            "track={track_id} HI_RES_LOSSLESS silently downgraded to {returned:?}; trying LOSSLESS FLAC first"
                        ));
                        continue;
                    }
                }

                let manifest_bits = info.bit_depth.filter(|&b| b > 0);
                let manifest_rate = info.sample_rate.filter(|&r| r > 0);
                match info
                    .unpack_manifest()
                    .and_then(|txt| {
                        crate::player::dash::parse_manifest(&info.manifest_mime_type, &txt)
                    }) {
                    Ok(crate::player::dash::ParsedManifest::DashSegments {
                        init_url,
                        segment_urls,
                        sample_rate,
                        bandwidth,
                        ..
                    }) => {
                        match download_dash_audio_bytes(&init_url, &segment_urls, generation, state)
                            .await
                        {
                            Ok(Some(bytes)) => {
                                let ext = decoder::detect_extension_hint(&init_url, &bytes)
                                    .or(Some("mp4"));
                                match start_decoded_bytes(
                                    bytes,
                                    ext,
                                    manifest_bits,
                                    manifest_rate.or(sample_rate),
                                    bandwidth,
                                    track_duration_secs,
                                    generation,
                                    state,
                                    &audio,
                                )
                                .await
                                {
                                    Ok(()) => return Ok(()),
                                    Err(e) => {
                                        log_daemon_error(&format!(
                                            "track={track_id} quality={q:?} dash decode err={e:#}"
                                        ));
                                    }
                                }
                            }
                            Ok(None) => return Ok(()),
                            Err(e) => {
                                log_daemon_error(&format!(
                                    "track={track_id} quality={q:?} dash download err={e:#}"
                                ));
                            }
                        }
                    }
                    Ok(crate::player::dash::ParsedManifest::DirectUrls { urls, .. }) => {
                        if let Some(primary_url) = urls.first() {
                            match download_audio_bytes(primary_url, generation, state).await {
                                Ok(Some(bytes)) => {
                                    let ext = decoder::detect_extension_hint(primary_url, &bytes);
                                    match start_decoded_bytes(
                                        bytes,
                                        ext,
                                        manifest_bits,
                                        manifest_rate,
                                        None,
                                        track_duration_secs,
                                        generation,
                                        state,
                                        &audio,
                                    )
                                    .await
                                    {
                                        Ok(()) => return Ok(()),
                                        Err(e) => {
                                            log_daemon_error(&format!(
                                                "track={track_id} quality={q:?} bts decode err={e:#}"
                                            ));
                                        }
                                    }
                                }
                                Ok(None) => return Ok(()),
                                Err(e) => {
                                    log_daemon_error(&format!(
                                        "track={track_id} quality={q:?} bts download err={e:#}"
                                    ));
                                }
                            }
                        }
                    }
                    Err(e) => {
                        log_daemon_error(&format!(
                            "track={track_id} quality={q:?} manifest_err={e:#}"
                        ));
                    }
                }
            }
            Err(e) => {
                log_daemon_error(&format!(
                    "track={track_id} quality={q:?} playbackinfo_err={e}"
                ));
            }
        }

        // 2. Fallback path: legacy `/tracks/{id}/urlpostpaywall` direct URL.
        match client.track_stream(track_id, q).await {
            Ok(track_stream) => {
                let Some(primary_url) = track_stream.primary_url().map(str::to_string) else {
                    last_err = Some(anyhow!("no stream URL returned for quality {q:?}"));
                    continue;
                };

                let bytes = match download_audio_bytes(&primary_url, generation, state).await {
                    Ok(Some(b)) => b,
                    Ok(None) => return Ok(()),
                    Err(e) => {
                        last_err = Some(e);
                        continue;
                    }
                };

                let ext_hint = decoder::detect_extension_hint(&primary_url, &bytes);
                match start_decoded_bytes(
                    bytes,
                    ext_hint,
                    None,
                    None,
                    None,
                    track_duration_secs,
                    generation,
                    state,
                    &audio,
                )
                .await
                {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        log_daemon_error(&format!(
                            "track={track_id} quality={q:?} codec={} ext={ext_hint:?} err={e:#}",
                            track_stream.codec
                        ));
                        last_err = Some(e);
                        continue;
                    }
                }
            }
            Err(e) => {
                let err = anyhow!("{e}");
                log_daemon_error(&format!("track={track_id} quality={q:?} stream_err={err:#}"));
                last_err = Some(err);
            }
        }
    }

    let final_err = last_err.unwrap_or_else(|| anyhow!("could not stream track {track_id}"));
    log_daemon_error(&format!("track={track_id} failed: {final_err:#}"));
    Err(final_err)
}

async fn check_playback_tick(
    state: &Arc<Mutex<DaemonState>>,
) -> (Option<usize>, Option<PendingScrobble>) {
    let mut s = state.lock().await;
    if s.buffering || s.paused || s.current_index.is_none() {
        if let Some(scrobbler) = s.scrobbler.as_mut() {
            scrobbler.pause();
        }
        return (None, None);
    }

    let now = Instant::now();
    let mut ready = s.scrobbler.as_mut().and_then(|sc| sc.tick_playing(now));
    let poll = s.audio.poll().await;
    let next = if poll.track_finished && poll.generation == s.generation {
        if ready.is_none() {
            ready = s
                .scrobbler
                .as_mut()
                .and_then(|sc| sc.on_track_finished(Instant::now()));
        }
        if let Some(cur) = s.current_index {
            if cur + 1 < s.queue.len() {
                // Immediately mark buffering & stop the finished sink so no duplicate
                // auto-advance can fire before `spawn_load_track` acquires the lock.
                s.buffering = true;
                s.audio.stop_track();
                Some(cur + 1)
            } else {
                s.paused = true;
                s.audio.stop_track();
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    (next, ready)
}

/// Entrypoint for `termitide __daemon`: hosts the built-in background audio engine.
pub async fn run_daemon(config: Config) -> Result<()> {
    let audio = Arc::new(backend::AudioHandle::start()?);
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .context("binding built-in player IPC port")?;
    let port = listener.local_addr()?.port();

    write_daemon_info(&DaemonInfo {
        port,
        pid: std::process::id(),
        version: DAEMON_VERSION.to_string(),
    })?;

    let state = Arc::new(Mutex::new(DaemonState::new(config, Arc::clone(&audio))));
    let (shutdown_tx, mut shutdown_rx) = mpsc::channel::<()>(1);
    let (media_tx, mut media_rx) = mpsc::unbounded_channel::<DaemonRequest>();
    let _media_listener = crate::player::mediakeys::MediaKeyListener::start(media_tx);
    let (tray_tx, mut tray_rx) =
        mpsc::unbounded_channel::<crate::player::systray::TrayAction>();
    let _systray = crate::player::systray::SystrayHandle::start(tray_tx);
    let mut kill_all_on_exit = false;

    // Track-completion auto-advance & Last.fm scrobble watcher.
    let watcher_state = Arc::clone(&state);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(200));
        loop {
            interval.tick().await;
            let (next_to_load, scrobble_ready) = check_playback_tick(&watcher_state).await;
            if let Some(scrobble) = scrobble_ready {
                spawn_lastfm_scrobble(scrobble);
            }
            if let Some(next_idx) = next_to_load {
                spawn_load_track(Arc::clone(&watcher_state), next_idx);
            }
        }
    });

    loop {
        tokio::select! {
            _ = shutdown_rx.recv() => {
                break;
            }
            Some(media_req) = media_rx.recv() => {
                let _ = process_request(media_req, &state, &shutdown_tx).await;
            }
            Some(tray_action) = tray_rx.recv() => {
                match tray_action {
                    crate::player::systray::TrayAction::Request(req) => {
                        let _ = process_request(req, &state, &shutdown_tx).await;
                    }
                    crate::player::systray::TrayAction::CloseApp => {
                        kill_all_on_exit = true;
                        break;
                    }
                }
            }
            accepted = listener.accept() => {
                let Ok((socket, _)) = accepted else { continue };
                let conn_state = Arc::clone(&state);
                let conn_shutdown = shutdown_tx.clone();
                tokio::spawn(async move {
                    let _ = handle_connection(socket, conn_state, conn_shutdown).await;
                });
            }
        }
    }

    drop(_systray);
    drop(_media_listener);
    audio.shutdown();
    cleanup_runtime_files();
    if kill_all_on_exit {
        crate::remote::cleanup_state_file();
        let _ = tokio::task::spawn_blocking(crate::player::ipc::kill_all_processes).await;
    }
    Ok(())
}

async fn handle_connection(
    socket: tokio::net::TcpStream,
    state: Arc<Mutex<DaemonState>>,
    shutdown_tx: mpsc::Sender<()>,
) -> Result<()> {
    let (read_half, mut write_half) = socket.into_split();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            break;
        }

        let response = match serde_json::from_str::<DaemonRequest>(&line) {
            Ok(req) => process_request(req, &state, &shutdown_tx).await,
            Err(e) => DaemonResponse::Error {
                message: format!("invalid request: {e}"),
            },
        };

        let mut serialized = serde_json::to_string(&response)?;
        serialized.push('\n');
        write_half.write_all(serialized.as_bytes()).await?;
        write_half.flush().await?;
    }
    Ok(())
}

async fn process_request(
    req: DaemonRequest,
    state: &Arc<Mutex<DaemonState>>,
    shutdown_tx: &mpsc::Sender<()>,
) -> DaemonResponse {
    match req {
        DaemonRequest::Load {
            items,
            start_index,
            quality,
            shuffle,
        } => {
            if items.is_empty() {
                return DaemonResponse::Error {
                    message: "cannot load an empty queue".into(),
                };
            }
            let raw_idx = start_index.min(items.len() - 1);
            let idx = {
                let mut s = state.lock().await;
                if let Some(flag) = shuffle {
                    s.shuffle = flag;
                }
                s.queue = items.clone();
                s.unshuffled_queue = None;
                s.quality = config::parse_quality(&quality);
                s.consecutive_errors = 0;
                if s.shuffle {
                    s.current_index = Some(raw_idx);
                    s.apply_shuffle();
                    0
                } else {
                    let _ = queue::save(&s.queue);
                    raw_idx
                }
            };
            spawn_load_track(Arc::clone(state), idx);
            DaemonResponse::Ok
        }
        DaemonRequest::Append { items, quality } => {
            if items.is_empty() {
                return DaemonResponse::Ok;
            }
            let start_if_idle = {
                let mut s = state.lock().await;
                let was_empty = s.queue.is_empty() || s.current_index.is_none();
                let first_new = s.queue.len();
                if let Some(orig) = s.unshuffled_queue.as_mut() {
                    orig.extend(items.clone());
                }
                s.queue.extend(items);
                if s.shuffle && !was_empty {
                    if let Some(cur) = s.current_index {
                        let start = (cur + 1).min(s.queue.len());
                        fastrand::shuffle(&mut s.queue[start..]);
                    }
                }
                s.quality = config::parse_quality(&quality);
                let _ = queue::save(&s.queue);
                if was_empty {
                    s.consecutive_errors = 0;
                    Some(first_new)
                } else {
                    None
                }
            };
            if let Some(idx) = start_if_idle {
                spawn_load_track(Arc::clone(state), idx);
            }
            DaemonResponse::Ok
        }
        DaemonRequest::Pause => {
            let mut s = state.lock().await;
            s.paused = true;
            if let Some(sc) = s.scrobbler.as_mut() {
                sc.pause();
            }
            s.audio.pause();
            DaemonResponse::Ok
        }
        DaemonRequest::Resume => {
            let mut s = state.lock().await;
            s.paused = false;
            s.audio.resume();
            DaemonResponse::Ok
        }
        DaemonRequest::Toggle => {
            let mut s = state.lock().await;
            s.paused = !s.paused;
            if s.paused {
                if let Some(sc) = s.scrobbler.as_mut() {
                    sc.pause();
                }
                s.audio.pause();
            } else {
                s.audio.resume();
            }
            DaemonResponse::Ok
        }
        DaemonRequest::Next => {
            let next_idx = {
                let mut s = state.lock().await;
                s.consecutive_errors = 0;
                s.current_index
                    .map(|i| i + 1)
                    .filter(|&i| i < s.queue.len())
            };
            if let Some(idx) = next_idx {
                spawn_load_track(Arc::clone(state), idx);
            }
            DaemonResponse::Ok
        }
        DaemonRequest::Prev => {
            let prev_idx = {
                let mut s = state.lock().await;
                s.consecutive_errors = 0;
                s.current_index.map(|i| i.saturating_sub(1))
            };
            if let Some(idx) = prev_idx {
                spawn_load_track(Arc::clone(state), idx);
            }
            DaemonResponse::Ok
        }
        DaemonRequest::Jump { index } => {
            let valid = {
                let mut s = state.lock().await;
                s.consecutive_errors = 0;
                index < s.queue.len()
            };
            if !valid {
                return DaemonResponse::Error {
                    message: format!("queue index {index} out of bounds"),
                };
            }
            spawn_load_track(Arc::clone(state), index);
            DaemonResponse::Ok
        }
        DaemonRequest::SeekRelative { delta_secs } => {
            let audio = { Arc::clone(&state.lock().await.audio) };
            match audio.seek_relative(delta_secs).await {
                Ok(()) => DaemonResponse::Ok,
                Err(e) => DaemonResponse::Error {
                    message: format!("{e:#}"),
                },
            }
        }
        DaemonRequest::SeekAbsolute { position_secs } => {
            let audio = { Arc::clone(&state.lock().await.audio) };
            match audio.seek_absolute(position_secs).await {
                Ok(()) => DaemonResponse::Ok,
                Err(e) => DaemonResponse::Error {
                    message: format!("{e:#}"),
                },
            }
        }
        DaemonRequest::SetVolume { level } => {
            let mut s = state.lock().await;
            s.volume = level.min(100);
            s.audio.set_volume(s.volume);
            DaemonResponse::Ok
        }
        DaemonRequest::SetShuffle { enabled } => {
            let mut s = state.lock().await;
            let target = enabled.unwrap_or(!s.shuffle);
            if target {
                s.apply_shuffle();
            } else {
                s.disable_shuffle();
            }
            DaemonResponse::Ok
        }
        DaemonRequest::Status => {
            let snap = { state.lock().await.snapshot().await };
            DaemonResponse::Status { snapshot: snap }
        }
        DaemonRequest::Quit => {
            {
                let mut s = state.lock().await;
                s.generation = s.generation.wrapping_add(1);
                s.paused = true;
                s.audio.stop_track();
            }
            let _ = shutdown_tx.try_send(());
            DaemonResponse::Ok
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_item(id: u64) -> QueueItem {
        QueueItem {
            track_id: id,
            title: format!("Track {id}"),
            artist: "Artist".into(),
            album: "Album".into(),
            duration: 180,
        }
    }

    #[tokio::test]
    async fn daemon_controls_volume_pause_toggle_and_quit() {
        let audio = Arc::new(backend::AudioHandle::start_dummy());
        let state = Arc::new(Mutex::new(DaemonState::new(Config::default(), audio)));
        let (shutdown_tx, mut shutdown_rx) = mpsc::channel(1);

        assert!(matches!(
            process_request(DaemonRequest::SetVolume { level: 65 }, &state, &shutdown_tx).await,
            DaemonResponse::Ok
        ));
        assert!(matches!(
            process_request(DaemonRequest::Resume, &state, &shutdown_tx).await,
            DaemonResponse::Ok
        ));
        let DaemonResponse::Status { snapshot } =
            process_request(DaemonRequest::Status, &state, &shutdown_tx).await
        else {
            panic!("expected Status response");
        };
        assert_eq!(snapshot.volume, 65);
        assert!(!snapshot.paused);

        let _ = process_request(DaemonRequest::Toggle, &state, &shutdown_tx).await;
        let DaemonResponse::Status { snapshot } =
            process_request(DaemonRequest::Status, &state, &shutdown_tx).await
        else {
            panic!("expected Status response");
        };
        assert!(snapshot.paused);

        let _ = process_request(DaemonRequest::Quit, &state, &shutdown_tx).await;
        assert!(shutdown_rx.try_recv().is_ok());
    }

    #[tokio::test]
    async fn daemon_shuffle_preserves_current_track_and_restores_original_order() {
        let audio = Arc::new(backend::AudioHandle::start_dummy());
        let mut daemon = DaemonState::new(Config::default(), audio);
        daemon.queue = (1..=20).map(mk_item).collect();
        daemon.current_index = Some(7); // Track 8 currently playing
        let state = Arc::new(Mutex::new(daemon));
        let (shutdown_tx, _shutdown_rx) = mpsc::channel(1);

        // Enable shuffle via toggle
        assert!(matches!(
            process_request(DaemonRequest::SetShuffle { enabled: None }, &state, &shutdown_tx).await,
            DaemonResponse::Ok
        ));
        let DaemonResponse::Status { snapshot } =
            process_request(DaemonRequest::Status, &state, &shutdown_tx).await
        else {
            panic!("expected Status response");
        };
        assert!(snapshot.shuffle);
        assert_eq!(snapshot.queue.len(), 20);
        assert_eq!(snapshot.queue_index, Some(0));
        assert_eq!(snapshot.queue[0].track_id, 8);
        let mut ids: Vec<u64> = snapshot.queue.iter().map(|i| i.track_id).collect();
        ids.sort();
        assert_eq!(ids, (1..=20).collect::<Vec<_>>());

        // Disable shuffle -> restores original order and keeps Track 8 at index 7
        assert!(matches!(
            process_request(
                DaemonRequest::SetShuffle {
                    enabled: Some(false)
                },
                &state,
                &shutdown_tx
            )
            .await,
            DaemonResponse::Ok
        ));
        let DaemonResponse::Status { snapshot } =
            process_request(DaemonRequest::Status, &state, &shutdown_tx).await
        else {
            panic!("expected Status response");
        };
        assert!(!snapshot.shuffle);
        assert_eq!(snapshot.queue_index, Some(7));
        assert_eq!(
            snapshot.queue.iter().map(|i| i.track_id).collect::<Vec<_>>(),
            (1..=20).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn auto_advance_triggers_even_after_status_polls() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let finished = Arc::new(AtomicBool::new(false));
        let audio = Arc::new(backend::AudioHandle::start_dummy_with_finish_flag(Arc::clone(
            &finished,
        )));
        let mut daemon = DaemonState::new(Config::default(), audio);
        daemon.queue = vec![mk_item(1), mk_item(2), mk_item(3)];
        daemon.current_index = Some(0);
        daemon.paused = false;
        daemon.buffering = false;
        let state = Arc::new(Mutex::new(daemon));
        let (shutdown_tx, _shutdown_rx) = mpsc::channel(1);

        // Track finishes on audio thread.
        finished.store(true, Ordering::SeqCst);

        // Simulate multiple TUI/CLI Status polls before the watcher runs.
        for _ in 0..5 {
            let resp = process_request(DaemonRequest::Status, &state, &shutdown_tx).await;
            assert!(matches!(resp, DaemonResponse::Status { .. }));
        }

        // Auto-advance watcher must STILL see track_finished and advance to index 1.
        let (next_idx, _) = check_playback_tick(&state).await;
        assert_eq!(next_idx, Some(1));

        // A subsequent tick before spawn_load_track runs must NOT double-advance.
        let (dup_idx, _) = check_playback_tick(&state).await;
        assert_eq!(dup_idx, None);
    }
}
