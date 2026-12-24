use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;

/// Parsed TIDAL playback manifest (either a direct BTS file URL or an MPEG-DASH fMP4 segment list).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedManifest {
    DirectUrls {
        urls: Vec<String>,
        codec: Option<String>,
    },
    DashSegments {
        init_url: String,
        segment_urls: Vec<String>,
        codec: Option<String>,
        sample_rate: Option<u32>,
        bandwidth: Option<u64>,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BtsManifest {
    #[serde(default)]
    urls: Vec<String>,
    #[serde(default)]
    codecs: Option<String>,
    #[serde(default)]
    mime_type: Option<String>,
}

/// Parse a decoded TIDAL playback manifest (`application/vnd.tidal.bts` JSON or
/// `application/dash+xml` MPEG-DASH MPD for HiRes 24-bit/192 kHz FLAC).
pub fn parse_manifest(mime_type: &str, manifest_text: &str) -> Result<ParsedManifest> {
    let trimmed = manifest_text.trim();
    if mime_type.eq_ignore_ascii_case("application/vnd.tidal.bts") || trimmed.starts_with('{') {
        let bts: BtsManifest =
            serde_json::from_str(trimmed).context("parsing TIDAL BTS JSON manifest")?;
        if bts.urls.is_empty() {
            bail!("TIDAL BTS manifest contained no stream URLs");
        }
        let codec = bts
            .codecs
            .filter(|s| !s.is_empty())
            .or(bts.mime_type.filter(|s| !s.is_empty()));
        return Ok(ParsedManifest::DirectUrls {
            urls: bts.urls,
            codec,
        });
    }

    if mime_type.to_ascii_lowercase().contains("dash+xml") || trimmed.starts_with('<') {
        return parse_dash_mpd(trimmed);
    }

    bail!("unsupported TIDAL manifest MIME type: {mime_type}")
}

fn unescape_xml(raw: &str) -> String {
    raw.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

/// Extract an XML attribute value (`name="value"` or `name='value'`) from an opening tag slice.
fn extract_attr(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{name}={quote}");
        let mut search_from = 0usize;
        while let Some(rel) = tag[search_from..].find(&needle) {
            let abs = search_from + rel;
            // Ensure attribute name boundary (preceded by whitespace or '<').
            let boundary_ok = abs == 0
                || tag.as_bytes()[abs - 1].is_ascii_whitespace()
                || tag.as_bytes()[abs - 1] == b'<';
            if boundary_ok {
                let val_start = abs + needle.len();
                if let Some(end_rel) = tag[val_start..].find(quote) {
                    return Some(unescape_xml(&tag[val_start..val_start + end_rel]));
                }
            }
            search_from = abs + needle.len();
        }
    }
    None
}

fn extract_tag_text(xml: &str, tag_name: &str) -> Option<String> {
    let open = format!("<{tag_name}");
    let close = format!("</{tag_name}>");
    let start = xml.find(&open)?;
    let gt = xml[start..].find('>')? + start + 1;
    let end = xml[gt..].find(&close)? + gt;
    Some(unescape_xml(xml[gt..end].trim()))
}

/// Parse an ISO-8601 duration like `PT3M25.432S` or `PT205.4S` into seconds.
fn parse_iso8601_duration_secs(raw: &str) -> Option<f64> {
    let s = raw.trim().strip_prefix("PT")?;
    let mut total = 0.0f64;
    let mut num = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            num.push(ch);
        } else {
            let v: f64 = num.parse().ok()?;
            num.clear();
            match ch {
                'H' | 'h' => total += v * 3600.0,
                'M' | 'm' => total += v * 60.0,
                'S' | 's' => total += v,
                _ => return None,
            }
        }
    }
    (total > 0.0).then_some(total)
}

fn count_timeline_segments(block: &str) -> Option<u64> {
    let tl_start = block.find("<SegmentTimeline")?;
    let tl_end = block[tl_start..]
        .find("</SegmentTimeline>")
        .map(|off| tl_start + off)
        .unwrap_or(block.len());
    let tl = &block[tl_start..tl_end];

    let mut count = 0u64;
    let mut cursor = 0usize;
    while let Some(rel) = tl[cursor..].find("<S") {
        let abs = cursor + rel;
        let next_byte = tl.as_bytes().get(abs + 2).copied().unwrap_or(b' ');
        if !next_byte.is_ascii_whitespace() && next_byte != b'>' && next_byte != b'/' {
            cursor = abs + 2;
            continue;
        }
        let Some(tag_end) = tl[abs..].find('>') else {
            break;
        };
        let s_tag = &tl[abs..abs + tag_end + 1];
        let repeat = extract_attr(s_tag, "r")
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        if repeat >= 0 {
            count = count.saturating_add(1 + repeat as u64);
        } else {
            count = count.saturating_add(1);
        }
        cursor = abs + tag_end + 1;
    }

    (count > 0).then_some(count)
}

fn resolve_url(base_url: Option<&str>, candidate: &str) -> String {
    if candidate.starts_with("http://") || candidate.starts_with("https://") {
        return candidate.to_string();
    }
    if let Some(base) = base_url {
        if base.ends_with('/') {
            format!("{base}{candidate}")
        } else if let Some((prefix, _)) = base.rsplit_once('/') {
            format!("{prefix}/{candidate}")
        } else {
            format!("{base}/{candidate}")
        }
    } else {
        candidate.to_string()
    }
}

fn render_media_template(template: &str, number: u64) -> String {
    if template.contains("$Number$") {
        return template.replace("$Number$", &number.to_string());
    }
    // Support printf-style `$Number%0Nd$` if present.
    if let Some(start) = template.find("$Number%") {
        if let Some(end_rel) = template[start + 1..].find('$') {
            let end = start + 1 + end_rel + 1;
            let spec = &template[start + 8..end - 1]; // e.g. "04d"
            let width: usize = spec
                .trim_end_matches('d')
                .trim_start_matches('0')
                .parse()
                .unwrap_or(0);
            let formatted = if width > 0 {
                format!("{number:0width$}")
            } else {
                number.to_string()
            };
            let mut out = String::with_capacity(template.len());
            out.push_str(&template[..start]);
            out.push_str(&formatted);
            out.push_str(&template[end..]);
            return out;
        }
    }
    template.to_string()
}

/// Rank a DASH `codecs` attribute by decoder support & quality preference so we always
/// prefer lossless (`flac`, `alac`) over lossy (`mp4a`, `mp3`, `opus`, `vorbis`) and
/// deprioritize unsupported spatial/proprietary codecs (`ec-3`, `ac-4`, `ac-3`, `mqa`).
fn codec_priority(codecs: Option<&str>) -> u8 {
    let Some(raw) = codecs else {
        return 1;
    };
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return 1;
    }
    if lower.contains("flac") || lower.contains("alac") {
        3
    } else if lower.contains("ec-3")
        || lower.contains("ac-4")
        || lower.contains("ac-3")
        || lower.contains("mqa")
        || lower.contains("dtsc")
        || lower.contains("dtsx")
    {
        0
    } else if lower.contains("mp4a")
        || lower.contains("aac")
        || lower.contains("mp3")
        || lower.contains("vorbis")
        || lower.contains("opus")
    {
        2
    } else {
        1
    }
}

fn parse_dash_mpd(mpd: &str) -> Result<ParsedManifest> {
    let global_base_url = extract_tag_text(mpd, "BaseURL");
    let mpd_duration_secs = mpd
        .find("<MPD")
        .and_then(|s| mpd[s..].find('>').map(|e| &mpd[s..s + e + 1]))
        .and_then(|tag| extract_attr(tag, "mediaPresentationDuration"))
        .and_then(|d| parse_iso8601_duration_secs(&d));

    // Split into `<AdaptationSet ...>...</AdaptationSet>` scopes so `<SegmentTemplate>`,
    // `<BaseURL>`, and `codecs` inherited from an AdaptationSet stay bound to the right one.
    let mut adaptation_sets: Vec<(&str, &str)> = Vec::new();
    let mut as_cursor = 0usize;
    while as_cursor < mpd.len() {
        let Some(rel) = mpd[as_cursor..].find("<AdaptationSet") else {
            break;
        };
        let abs = as_cursor + rel;
        let Some(tag_end_rel) = mpd[abs..].find('>') else {
            break;
        };
        let open_end = abs + tag_end_rel + 1;
        let open_tag = &mpd[abs..open_end];
        let close_pos = if open_tag.ends_with("/>") {
            open_end
        } else {
            mpd[open_end..]
                .find("</AdaptationSet>")
                .map(|off| open_end + off)
                .unwrap_or(mpd.len())
        };
        adaptation_sets.push((open_tag, &mpd[abs..close_pos]));
        as_cursor = close_pos.saturating_add(1);
    }
    if adaptation_sets.is_empty() {
        adaptation_sets.push(("", mpd));
    }

    // Collect all `<Representation>` blocks across all AdaptationSets with their parent scope.
    // Tuple: (codec_prio, bandwidth, open_tag, rep_body, parent_as_tag, parent_as_body)
    let mut reps: Vec<(u8, u64, &str, &str, &str, &str)> = Vec::new();
    for (as_tag, as_body) in &adaptation_sets {
        let as_codecs = extract_attr(as_tag, "codecs");
        let mut cursor = 0usize;
        while cursor < as_body.len() {
            let Some(rel) = as_body[cursor..].find("<Representation") else {
                break;
            };
            let abs = cursor + rel;
            let Some(tag_end_rel) = as_body[abs..].find('>') else {
                break;
            };
            let open_end = abs + tag_end_rel + 1;
            let open_tag = &as_body[abs..open_end];
            let close_pos = if open_tag.ends_with("/>") {
                open_end
            } else {
                as_body[open_end..]
                    .find("</Representation>")
                    .map(|off| open_end + off)
                    .unwrap_or(as_body.len())
            };
            let body = &as_body[abs..close_pos];
            let bw = extract_attr(open_tag, "bandwidth")
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            let rep_codec = extract_attr(open_tag, "codecs").or_else(|| as_codecs.clone());
            let prio = codec_priority(rep_codec.as_deref());
            reps.push((prio, bw, open_tag, body, as_tag, as_body));
            cursor = close_pos.saturating_add(1);
        }
    }

    // Sort descending by (codec_priority, bandwidth) so supported lossless FLAC always wins
    // over unsupported spatial codecs or lower-bitrate AAC.
    reps.sort_by(|a, b| (b.0, b.1).cmp(&(a.0, a.1)));

    let (rep_tag, rep_body, bw, parent_as_tag, parent_as_body) = reps
        .first()
        .map(|&(_, bw, tag, body, as_tag, as_body)| {
            (
                Some(tag),
                body,
                (bw > 0).then_some(bw),
                as_tag,
                as_body,
            )
        })
        .unwrap_or((None, mpd, None, "", mpd));

    let codec = rep_tag
        .and_then(|t| extract_attr(t, "codecs"))
        .or_else(|| extract_attr(parent_as_tag, "codecs"));
    let sample_rate = rep_tag
        .and_then(|t| extract_attr(t, "audioSamplingRate"))
        .or_else(|| extract_attr(parent_as_tag, "audioSamplingRate"))
        .and_then(|v| v.parse::<u32>().ok());
    let rep_base_url = extract_tag_text(rep_body, "BaseURL")
        .or_else(|| extract_tag_text(parent_as_body, "BaseURL"))
        .or(global_base_url);

    let tmpl_scope = if rep_body.contains("<SegmentTemplate") {
        rep_body
    } else if parent_as_body.contains("<SegmentTemplate") {
        parent_as_body
    } else {
        mpd
    };

    let Some(tmpl_start) = tmpl_scope.find("<SegmentTemplate") else {
        // Fallback: single <BaseURL> inside Representation (non-segmented DASH).
        if let Some(single_url) = rep_base_url {
            return Ok(ParsedManifest::DirectUrls {
                urls: vec![single_url],
                codec,
            });
        }
        return Err(anyhow!("DASH MPD missing SegmentTemplate and BaseURL"));
    };

    let tmpl_open_end = tmpl_scope[tmpl_start..]
        .find('>')
        .map(|off| tmpl_start + off + 1)
        .ok_or_else(|| anyhow!("malformed SegmentTemplate tag in DASH MPD"))?;
    let tmpl_open = &tmpl_scope[tmpl_start..tmpl_open_end];

    let init_attr = extract_attr(tmpl_open, "initialization")
        .ok_or_else(|| anyhow!("DASH SegmentTemplate missing initialization attribute"))?;
    let media_attr = extract_attr(tmpl_open, "media")
        .ok_or_else(|| anyhow!("DASH SegmentTemplate missing media attribute"))?;
    let start_number = extract_attr(tmpl_open, "startNumber")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(1);

    let total_segments = count_timeline_segments(tmpl_scope)
        .or_else(|| {
            let seg_dur = extract_attr(tmpl_open, "duration")?.parse::<f64>().ok()?;
            let timescale = extract_attr(tmpl_open, "timescale")
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(1.0);
            let total_secs = mpd_duration_secs?;
            if seg_dur > 0.0 && timescale > 0.0 {
                Some(((total_secs * timescale) / seg_dur).ceil().max(1.0) as u64)
            } else {
                None
            }
        })
        .ok_or_else(|| anyhow!("could not determine DASH segment count from MPD"))?;

    let init_url = resolve_url(rep_base_url.as_deref(), &init_attr);
    let media_resolved = resolve_url(rep_base_url.as_deref(), &media_attr);
    let mut segment_urls = Vec::with_capacity(total_segments as usize);
    for i in 0..total_segments {
        segment_urls.push(render_media_template(&media_resolved, start_number + i));
    }

    Ok(ParsedManifest::DashSegments {
        init_url,
        segment_urls,
        codec,
        sample_rate,
        bandwidth: bw,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tidal_hires_flac_dash_mpd_manifest() {
        let mpd = r#"<?xml version="1.0" encoding="UTF-8"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" mediaPresentationDuration="PT3M20.5S" type="static">
  <Period id="0">
    <AdaptationSet id="0" contentType="audio" mimeType="audio/mp4">
      <Representation id="0" codecs="flac" bandwidth="5120000" audioSamplingRate="192000">
        <SegmentTemplate timescale="192000" initialization="https://sp-pr-fa.audio.tidal.com/hires/0.mp4?a=1&amp;b=2" media="https://sp-pr-fa.audio.tidal.com/hires/$Number$.mp4?a=1&amp;b=2" startNumber="1">
          <SegmentTimeline>
            <S d="770048" r="2"/>
            <S d="234567"/>
          </SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;

        let parsed = parse_manifest("application/dash+xml", mpd).unwrap();
        match parsed {
            ParsedManifest::DashSegments {
                init_url,
                segment_urls,
                codec,
                sample_rate,
                bandwidth,
            } => {
                assert_eq!(
                    init_url,
                    "https://sp-pr-fa.audio.tidal.com/hires/0.mp4?a=1&b=2"
                );
                assert_eq!(segment_urls.len(), 4);
                assert_eq!(
                    segment_urls[0],
                    "https://sp-pr-fa.audio.tidal.com/hires/1.mp4?a=1&b=2"
                );
                assert_eq!(
                    segment_urls[3],
                    "https://sp-pr-fa.audio.tidal.com/hires/4.mp4?a=1&b=2"
                );
                assert_eq!(codec.as_deref(), Some("flac"));
                assert_eq!(sample_rate, Some(192000));
                assert_eq!(bandwidth, Some(5120000));
            }
            _ => panic!("expected DashSegments"),
        }
    }

    #[test]
    fn parses_tidal_bts_json_manifest() {
        let json = r#"{"mimeType":"audio/flac","codecs":"flac","urls":["https://sp-pr-fa.audio.tidal.com/track.flac?token=xyz"]}"#;
        let parsed = parse_manifest("application/vnd.tidal.bts", json).unwrap();
        match parsed {
            ParsedManifest::DirectUrls { urls, codec } => {
                assert_eq!(urls.len(), 1);
                assert!(urls[0].contains("track.flac"));
                assert_eq!(codec.as_deref(), Some("flac"));
            }
            _ => panic!("expected DirectUrls"),
        }
    }

    #[test]
    fn picks_highest_bandwidth_representation_in_multi_rep_mpd() {
        let mpd = r#"<MPD mediaPresentationDuration="PT10S">
  <Period>
    <AdaptationSet mimeType="audio/mp4">
      <Representation id="low" codecs="mp4a.40.2" bandwidth="320000" audioSamplingRate="44100">
        <SegmentTemplate initialization="https://cdn/low/init.mp4" media="https://cdn/low/$Number$.mp4" startNumber="1">
          <SegmentTimeline><S d="1000"/></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
      <Representation id="hi" codecs="flac" bandwidth="6400000" audioSamplingRate="192000">
        <SegmentTemplate initialization="https://cdn/hi/init.mp4" media="https://cdn/hi/$Number$.mp4" startNumber="1">
          <SegmentTimeline><S d="1000" r="1"/></SegmentTimeline>
        </SegmentTemplate>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;

        let parsed = parse_manifest("application/dash+xml", mpd).unwrap();
        match parsed {
            ParsedManifest::DashSegments {
                init_url,
                segment_urls,
                sample_rate,
                bandwidth,
                ..
            } => {
                assert_eq!(init_url, "https://cdn/hi/init.mp4");
                assert_eq!(segment_urls.len(), 2);
                assert_eq!(sample_rate, Some(192000));
                assert_eq!(bandwidth, Some(6400000));
            }
            _ => panic!("expected DashSegments"),
        }
    }

    #[test]
    fn prefers_flac_over_higher_bandwidth_unsupported_codec_and_scopes_adaptation_set() {
        let mpd = r#"<MPD mediaPresentationDuration="PT10S">
  <Period>
    <AdaptationSet mimeType="audio/mp4" codecs="ec-3">
      <SegmentTemplate initialization="https://cdn/atmos/init.mp4" media="https://cdn/atmos/$Number$.mp4" startNumber="1">
        <SegmentTimeline><S d="1000"/></SegmentTimeline>
      </SegmentTemplate>
      <Representation id="atmos" bandwidth="9000000" audioSamplingRate="48000"/>
    </AdaptationSet>
    <AdaptationSet mimeType="audio/mp4" codecs="flac">
      <SegmentTemplate initialization="https://cdn/flac/init.mp4" media="https://cdn/flac/$Number$.mp4" startNumber="1">
        <SegmentTimeline><S d="1000" r="2"/></SegmentTimeline>
      </SegmentTemplate>
      <Representation id="flac" bandwidth="5200000" audioSamplingRate="96000"/>
    </AdaptationSet>
  </Period>
</MPD>"#;

        let parsed = parse_manifest("application/dash+xml", mpd).unwrap();
        match parsed {
            ParsedManifest::DashSegments {
                init_url,
                segment_urls,
                codec,
                sample_rate,
                bandwidth,
            } => {
                assert_eq!(init_url, "https://cdn/flac/init.mp4");
                assert_eq!(segment_urls.len(), 3);
                assert_eq!(codec.as_deref(), Some("flac"));
                assert_eq!(sample_rate, Some(96000));
                assert_eq!(bandwidth, Some(5200000));
            }
            _ => panic!("expected DashSegments"),
        }
    }
}
