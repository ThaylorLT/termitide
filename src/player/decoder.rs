use anyhow::{anyhow, Context, Result};
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;
use symphonia::core::audio::{SampleBuffer, SignalSpec};
use symphonia::core::codecs::{
    CodecType, Decoder, DecoderOptions, CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_FLAC,
    CODEC_TYPE_MP3, CODEC_TYPE_NULL, CODEC_TYPE_OPUS, CODEC_TYPE_PCM_F32LE, CODEC_TYPE_PCM_S16LE,
    CODEC_TYPE_PCM_S24LE, CODEC_TYPE_PCM_S32LE, CODEC_TYPE_VORBIS,
};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::{Time, TimeBase};

const MAX_CONSECUTIVE_DECODE_ERRORS: usize = 16;

fn codec_label(codec: CodecType) -> &'static str {
    match codec {
        CODEC_TYPE_FLAC => "FLAC",
        CODEC_TYPE_AAC => "AAC",
        CODEC_TYPE_MP3 => "MP3",
        CODEC_TYPE_VORBIS => "OGG",
        CODEC_TYPE_OPUS => "OPUS",
        CODEC_TYPE_ALAC => "ALAC",
        c if c == CODEC_TYPE_PCM_S16LE
            || c == CODEC_TYPE_PCM_S24LE
            || c == CODEC_TYPE_PCM_S32LE
            || c == CODEC_TYPE_PCM_F32LE =>
        {
            "PCM"
        }
        _ => "AUDIO",
    }
}

/// `MediaSource` wrapper that preserves `byte_len()` so Symphonia's ISOMP4 (M4A/MP4)
/// and FLAC demuxers can seek cleanly during initialization and playback.
pub struct SizedMediaSource<R> {
    inner: R,
    byte_len: Option<u64>,
}

impl<R: Read + Seek + Send + Sync> SizedMediaSource<R> {
    pub fn new(inner: R, byte_len: Option<u64>) -> Self {
        Self { inner, byte_len }
    }
}

impl<R: Read + Seek + Send + Sync> MediaSource for SizedMediaSource<R> {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.byte_len
    }
}

impl<R: Read + Seek + Send + Sync> Read for SizedMediaSource<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

impl<R: Read + Seek + Send + Sync> Seek for SizedMediaSource<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

/// Pure-Rust streaming audio decoder backed by Symphonia (FLAC, AAC/MP4, MP3, Vorbis, WAV).
/// Outputs 32-bit float (`f32`) PCM so 24-bit HiRes FLAC streams preserve full dynamic range.
pub struct SymphoniaSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    spec: SignalSpec,
    bits_per_sample: Option<u32>,
    codec_name: &'static str,
    buffer: SampleBuffer<f32>,
    sample_idx: usize,
    total_duration: Option<Duration>,
    time_base: Option<TimeBase>,
}

impl SymphoniaSource {
    pub fn new<R>(reader: R, byte_len: Option<u64>, extension_hint: Option<&str>) -> Result<Self>
    where
        R: Read + Seek + Send + Sync + 'static,
    {
        let media_source = SizedMediaSource::new(reader, byte_len);
        let mss = MediaSourceStream::new(Box::new(media_source), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = extension_hint {
            hint.with_extension(ext);
        }

        let format_opts = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let metadata_opts = MetadataOptions::default();

        let probed = symphonia::default::get_probe()
            .format(&hint, mss, &format_opts, &metadata_opts)
            .map_err(|e| anyhow!("probing audio stream format: {e}"))?;

        let mut format = probed.format;

        let track = format
            .default_track()
            .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .or_else(|| {
                format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            })
            .context("no supported audio track found in stream")?;

        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let bits_per_sample = codec_params
            .bits_per_sample
            .or(codec_params.bits_per_coded_sample);
        let codec_name = codec_label(codec_params.codec);
        let time_base = codec_params.time_base;
        let total_duration = time_base.zip(codec_params.n_frames).map(|(tb, frames)| {
            let t = tb.calc_time(frames);
            Duration::from_secs(t.seconds) + Duration::from_secs_f64(t.frac)
        });

        let mut decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| anyhow!("creating audio codec decoder: {e}"))?;

        // Decode the first valid packet to learn exact SignalSpec and prime the sample buffer.
        let (spec, buffer) = decode_first_packet(&mut *format, &mut *decoder, track_id)?;

        Ok(Self {
            format,
            decoder,
            track_id,
            spec,
            bits_per_sample,
            codec_name,
            buffer,
            sample_idx: 0,
            total_duration,
            time_base,
        })
    }

    pub fn channels(&self) -> u16 {
        self.spec.channels.count() as u16
    }

    pub fn sample_rate(&self) -> u32 {
        self.spec.rate
    }

    pub fn bits_per_sample(&self) -> Option<u32> {
        self.bits_per_sample
    }

    pub fn codec_name(&self) -> &'static str {
        self.codec_name
    }

    pub fn total_duration(&self) -> Option<Duration> {
        self.total_duration
    }

    pub fn seek_to(&mut self, pos: Duration) -> Result<()> {
        let secs = pos.as_secs();
        let frac = pos.subsec_nanos() as f64 / 1_000_000_000.0;
        let target = Time::new(secs, frac);

        let seek_to = if let Some(tb) = self.time_base {
            SeekTo::TimeStamp {
                ts: tb.calc_timestamp(target),
                track_id: self.track_id,
            }
        } else {
            SeekTo::Time {
                time: target,
                track_id: Some(self.track_id),
            }
        };

        self.format
            .seek(SeekMode::Coarse, seek_to)
            .map_err(|e| anyhow!("seek failed: {e}"))?;
        self.decoder.reset();
        self.buffer.clear();
        self.sample_idx = 0;
        Ok(())
    }

    fn refill_buffer(&mut self) -> bool {
        let mut decode_errors = 0usize;
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(_) => return false,
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    if decoded.frames() == 0 {
                        continue;
                    }
                    let spec = *decoded.spec();
                    let capacity = decoded.capacity() as u64;
                    if self.buffer.capacity() < decoded.capacity() * spec.channels.count() {
                        self.buffer = SampleBuffer::new(capacity, spec);
                    }
                    self.spec = spec;
                    self.buffer.copy_interleaved_ref(decoded);
                    self.sample_idx = 0;
                    return !self.buffer.samples().is_empty();
                }
                Err(SymphoniaError::DecodeError(_)) => {
                    decode_errors += 1;
                    if decode_errors > MAX_CONSECUTIVE_DECODE_ERRORS {
                        return false;
                    }
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                }
                Err(_) => return false,
            }
        }
    }
}

fn decode_first_packet(
    format: &mut dyn FormatReader,
    decoder: &mut dyn Decoder,
    track_id: u32,
) -> Result<(SignalSpec, SampleBuffer<f32>)> {
    let mut decode_errors = 0usize;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(e) => return Err(anyhow!("reading initial audio packet: {e}")),
        };

        if packet.track_id() != track_id {
            continue;
        }

        match decoder.decode(&packet) {
            Ok(decoded) => {
                if decoded.frames() == 0 {
                    continue;
                }
                let spec = *decoded.spec();
                let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                buffer.copy_interleaved_ref(decoded);
                return Ok((spec, buffer));
            }
            Err(SymphoniaError::DecodeError(e)) => {
                decode_errors += 1;
                if decode_errors > MAX_CONSECUTIVE_DECODE_ERRORS {
                    return Err(anyhow!("decoding initial audio packet: {e}"));
                }
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
            }
            Err(e) => return Err(anyhow!("decoding initial audio packet: {e}")),
        }
    }
}

impl Iterator for SymphoniaSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.sample_idx >= self.buffer.samples().len() && !self.refill_buffer() {
            return None;
        }
        let sample = self.buffer.samples()[self.sample_idx];
        self.sample_idx += 1;
        Some(sample)
    }
}

/// Infer a container extension hint from audio magic bytes first, then URL path.
pub fn detect_extension_hint(url: &str, head: &[u8]) -> Option<&'static str> {
    if head.len() >= 4 {
        if &head[0..4] == b"fLaC" {
            return Some("flac");
        }
        if &head[0..4] == b"OggS" {
            return Some("ogg");
        }
        if &head[0..4] == b"RIFF" {
            return Some("wav");
        }
        if &head[0..3] == b"ID3" {
            return Some("mp3");
        }
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return Some("mp4");
    }
    extension_hint_from_url(url)
}

/// Infer a container extension hint from the TIDAL stream URL (before query string).
pub fn extension_hint_from_url(url: &str) -> Option<&'static str> {
    let path = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if path.ends_with(".flac") {
        Some("flac")
    } else if path.ends_with(".mp4") {
        Some("mp4")
    } else if path.ends_with(".m4a") {
        Some("m4a")
    } else if path.ends_with(".mp3") {
        Some("mp3")
    } else if path.ends_with(".ogg") {
        Some("ogg")
    } else if path.ends_with(".wav") {
        Some("wav")
    } else {
        None
    }
}

impl rodio::Source for SymphoniaSource {
    #[inline]
    fn current_frame_len(&self) -> Option<usize> {
        Some(self.buffer.samples().len().saturating_sub(self.sample_idx))
    }

    #[inline]
    fn channels(&self) -> u16 {
        SymphoniaSource::channels(self)
    }

    #[inline]
    fn sample_rate(&self) -> u32 {
        SymphoniaSource::sample_rate(self)
    }

    #[inline]
    fn total_duration(&self) -> Option<Duration> {
        SymphoniaSource::total_duration(self)
    }

    fn try_seek(&mut self, pos: Duration) -> std::result::Result<(), rodio::source::SeekError> {
        self.seek_to(pos)
            .map_err(|_| rodio::source::SeekError::NotSupported {
                underlying_source: "SymphoniaSource",
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn extracts_extension_hints_from_signed_tidal_urls() {
        assert_eq!(
            extension_hint_from_url("https://sp-pr-fa.audio.tidal.com/mediatracks/abc.flac?token=123"),
            Some("flac")
        );
        assert_eq!(
            extension_hint_from_url("https://sp-pr-fa.audio.tidal.com/mediatracks/abc.mp4?token=123"),
            Some("mp4")
        );
        assert_eq!(
            extension_hint_from_url("https://sp-pr-fa.audio.tidal.com/mediatracks/abc.m4a?token=123"),
            Some("m4a")
        );
        assert_eq!(
            extension_hint_from_url("https://sp-pr-fa.audio.tidal.com/mediatracks/noext?token=123"),
            None
        );
    }

    #[test]
    fn decodes_and_seeks_real_flac_and_mp4_containers_without_panicking() {
        let tmp = std::env::temp_dir().join(format!("tidal_symphonia_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);

        let formats = [
            ("test.flac", vec!["-c:a", "flac"]),
            ("test_aac.m4a", vec!["-c:a", "aac", "-b:a", "128k"]),
            ("test_flac.mp4", vec!["-c:a", "flac", "-strict", "-2"]),
        ];

        for (filename, codec_args) in formats {
            let out_path = tmp.join(filename);
            let status = std::process::Command::new("ffmpeg")
                .args(["-f", "lavfi", "-i", "sine=frequency=440:duration=2"])
                .args(&codec_args)
                .arg("-y")
                .arg(&out_path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();

            let Ok(st) = status else {
                // Skip if ffmpeg isn't available on the build host.
                continue;
            };
            assert!(st.success(), "ffmpeg failed generating {filename}");

            let bytes = std::fs::read(&out_path).unwrap();
            let len = bytes.len() as u64;
            let hint = extension_hint_from_url(filename);

            let mut src = SymphoniaSource::new(Cursor::new(bytes), Some(len), hint)
                .unwrap_or_else(|e| panic!("failed to decode {filename}: {e:#}"));
            assert!(src.sample_rate() > 0, "{filename} sample_rate");
            assert!(src.channels() > 0, "{filename} channels");

            let mut count = 0usize;
            for _ in 0..4096 {
                if src.next().is_some() {
                    count += 1;
                }
            }
            assert!(count > 0, "{filename} yielded no PCM samples");

            // Verify seeking works cleanly without panicking.
            src.seek_to(Duration::from_secs(1))
                .unwrap_or_else(|e| panic!("seek failed for {filename}: {e:#}"));
            assert!(src.next().is_some(), "{filename} yielded no samples after seek");
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
