use serde::Deserialize;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LyricLine {
  pub time_ms: u128,
  pub text: String,
}

#[derive(Clone, Debug)]
pub enum LyricsStatus {
  Idle,
  Loading,
  Synced(Vec<LyricLine>),
  Plain(Vec<String>),
  NotFound,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
struct LrcLibResponse {
  synced_lyrics: Option<String>,
  plain_lyrics: Option<String>,
  instrumental: Option<bool>,
}

/// Parse LRC format (`[mm:ss.xx] text` or `[mm:ss.xxx] text`) into sorted timed lines.
pub fn parse_lrc(lrc: &str) -> Vec<LyricLine> {
  let mut lines = Vec::new();

  for raw_line in lrc.lines() {
    let mut rest = raw_line.trim();
    let mut timestamps = Vec::new();

    while rest.starts_with('[') {
      if let Some(end) = rest.find(']') {
        let tag = &rest[1..end];
        if let Some(ms) = parse_timestamp(tag) {
          timestamps.push(ms);
        }
        rest = rest[end + 1..].trim_start();
      } else {
        break;
      }
    }

    let text = rest.trim().to_string();
    for time_ms in timestamps {
      lines.push(LyricLine {
        time_ms,
        text: text.clone(),
      });
    }
  }

  lines.sort_by_key(|l| l.time_ms);
  lines
}

fn parse_timestamp(tag: &str) -> Option<u128> {
  let mut parts = tag.split(':');
  let mins: u128 = parts.next()?.trim().parse().ok()?;
  let sec_part = parts.next()?.trim();
  if parts.next().is_some() {
    return None;
  }

  let (secs, frac_ms) = if let Some(dot) = sec_part.find('.') {
    let s: u128 = sec_part[..dot].parse().ok()?;
    let frac_str = &sec_part[dot + 1..];
    let frac_val: u128 = frac_str.parse().ok()?;
    let ms = match frac_str.len() {
      1 => frac_val * 100,
      2 => frac_val * 10,
      3 => frac_val,
      _ => frac_val / 10u128.pow((frac_str.len() - 3) as u32),
    };
    (s, ms)
  } else {
    let s: u128 = sec_part.parse().ok()?;
    (s, 0)
  };

  Some(mins * 60_000 + secs * 1_000 + frac_ms)
}

/// Find the active lyric index for the current song progress in milliseconds.
pub fn active_lyric_index(lines: &[LyricLine], progress_ms: u128) -> Option<usize> {
  if lines.is_empty() {
    return None;
  }
  let mut active = None;
  for (i, line) in lines.iter().enumerate() {
    if line.time_ms <= progress_ms {
      active = Some(i);
    } else {
      break;
    }
  }
  active
}

fn from_lrclib(entry: LrcLibResponse) -> LyricsStatus {
  if entry.instrumental.unwrap_or(false) {
    return LyricsStatus::Plain(vec!["♪ Instrumental ♪".to_string()]);
  }
  if let Some(synced) = entry.synced_lyrics {
    let parsed = parse_lrc(&synced);
    if !parsed.is_empty() {
      return LyricsStatus::Synced(parsed);
    }
  }
  if let Some(plain) = entry.plain_lyrics {
    let lines: Vec<String> = plain.lines().map(|l| l.to_string()).collect();
    if !lines.is_empty() {
      return LyricsStatus::Plain(lines);
    }
  }
  LyricsStatus::NotFound
}

pub async fn fetch_lyrics(
  artist: &str,
  track: &str,
  album: &str,
  duration_ms: u32,
) -> LyricsStatus {
  let client = match reqwest::Client::builder()
    .timeout(Duration::from_secs(6))
    .user_agent("spotify-tui/0.25.0 (https://github.com/shokucl/spotify-tui)")
    .build()
  {
    Ok(c) => c,
    Err(_) => return LyricsStatus::NotFound,
  };

  let duration_sec = (duration_ms / 1000).to_string();

  // 1. Exact lookup on lrclib.net
  if let Ok(resp) = client
    .get("https://lrclib.net/api/get")
    .query(&[
      ("artist_name", artist),
      ("track_name", track),
      ("album_name", album),
      ("duration", duration_sec.as_str()),
    ])
    .send()
    .await
  {
    if resp.status().is_success() {
      if let Ok(parsed) = resp.json::<LrcLibResponse>().await {
        let status = from_lrclib(parsed);
        if !matches!(status, LyricsStatus::NotFound) {
          return status;
        }
      }
    }
  }

  // 2. Fallback search by track + artist
  if let Ok(resp) = client
    .get("https://lrclib.net/api/search")
    .query(&[("track_name", track), ("artist_name", artist)])
    .send()
    .await
  {
    if resp.status().is_success() {
      if let Ok(mut list) = resp.json::<Vec<LrcLibResponse>>().await {
        // Prefer an entry with synced lyrics
        if let Some(idx) = list.iter().position(|e| e.synced_lyrics.is_some()) {
          return from_lrclib(list.swap_remove(idx));
        }
        if let Some(first) = list.into_iter().next() {
          return from_lrclib(first);
        }
      }
    }
  }

  LyricsStatus::NotFound
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_lrc_timestamps_and_finds_active_line() {
    let lrc = "\
[00:12.50] Primera linea
[00:25.125] Segunda linea
[01:02.00] Tercera linea
";
    let parsed = parse_lrc(lrc);
    assert_eq!(parsed.len(), 3);
    assert_eq!(parsed[0].time_ms, 12_500);
    assert_eq!(parsed[1].time_ms, 25_125);
    assert_eq!(parsed[2].time_ms, 62_000);

    assert_eq!(active_lyric_index(&parsed, 5_000), None);
    assert_eq!(active_lyric_index(&parsed, 12_500), Some(0));
    assert_eq!(active_lyric_index(&parsed, 30_000), Some(1));
    assert_eq!(active_lyric_index(&parsed, 70_000), Some(2));
  }
}
