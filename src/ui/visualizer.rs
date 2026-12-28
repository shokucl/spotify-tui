use crate::app::App;
use crate::banner::BANNER;
use crate::lyrics::{active_lyric_index, LyricsStatus};
use crate::visualizer::{BAND_LABELS, NUM_BANDS};
use rspotify::model::PlayingItem;
use tui::{
  backend::Backend,
  buffer::Buffer,
  layout::{Alignment, Constraint, Direction, Layout, Rect},
  style::{Color, Modifier, Style},
  text::{Span, Spans, Text},
  widgets::{Block, Borders, Paragraph, Widget, Wrap},
  Frame,
};

const BLOCKS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

struct SpectrumWidget {
  bars: [f32; NUM_BANDS],
  peaks: [f32; NUM_BANDS],
}

impl Widget for SpectrumWidget {
  fn render(self, area: Rect, buf: &mut Buffer) {
    if area.width < NUM_BANDS as u16 || area.height < 3 {
      return;
    }

    let label_y = area.y + area.height - 1;
    let bar_area_height = area.height - 1;
    let total_width = area.width as usize;

    // Distribute width evenly across the 16 Hz bands with 1-cell gap when possible
    let gap = if total_width >= NUM_BANDS * 3 { 1 } else { 0 };
    let usable = total_width.saturating_sub(gap * (NUM_BANDS - 1));
    let bar_w = (usable / NUM_BANDS).max(1);
    let used_width = bar_w * NUM_BANDS + gap * (NUM_BANDS - 1);
    let left_pad = (total_width.saturating_sub(used_width)) / 2;

    for i in 0..NUM_BANDS {
      let x_start = area.x as usize + left_pad + i * (bar_w + gap);
      let val = self.bars[i].max(0.0).min(1.0);
      let peak = self.peaks[i].max(0.0).min(1.0);

      let total_sub_rows = (bar_area_height as f32) * 8.0;
      let filled_sub = (val * total_sub_rows).round() as usize;
      let full_rows = filled_sub / 8;
      let rem_sub = filled_sub % 8;

      // Peak row index from bottom (0 = bottom row)
      let peak_row = if peak > 0.03 {
        Some(((peak * (bar_area_height as f32 - 1.0)).round() as u16).min(bar_area_height - 1))
      } else {
        None
      };

      for row_from_bottom in 0..bar_area_height {
        let y = label_y - 1 - row_from_bottom;
        let ratio = (row_from_bottom as f32 + 0.5) / (bar_area_height as f32);

        let color = if ratio < 0.35 {
          Color::Cyan
        } else if ratio < 0.68 {
          Color::LightGreen
        } else if ratio < 0.86 {
          Color::Yellow
        } else {
          Color::LightMagenta
        };

        let ch_opt = if (row_from_bottom as usize) < full_rows {
          Some(('█', Style::default().fg(color)))
        } else if (row_from_bottom as usize) == full_rows && rem_sub > 0 {
          Some((BLOCKS[rem_sub - 1], Style::default().fg(color)))
        } else if row_from_bottom == 0 && filled_sub == 0 {
          Some(('▁', Style::default().fg(Color::DarkGray)))
        } else if peak_row == Some(row_from_bottom) {
          Some((
            '━',
            Style::default()
              .fg(Color::White)
              .add_modifier(Modifier::BOLD),
          ))
        } else {
          None
        };

        if let Some((ch, style)) = ch_opt {
          for dx in 0..bar_w {
            let x = (x_start + dx) as u16;
            if x < area.x + area.width && y >= area.y && y < label_y {
              buf.get_mut(x, y).set_char(ch).set_style(style);
            }
          }
        }
      }

      // Draw Hz label centered below the bar
      let label = BAND_LABELS[i];
      let slot_w = bar_w + gap;
      let label_x = if label.len() <= slot_w {
        x_start + (bar_w.saturating_sub(label.len())) / 2
      } else {
        x_start
      };
      let label_style = Style::default().fg(Color::Gray);
      for (k, c) in label.chars().enumerate() {
        let x = (label_x + k) as u16;
        if x < area.x + area.width {
          buf.get_mut(x, label_y).set_char(c).set_style(label_style);
        }
      }
    }
  }
}

pub fn draw_lyrics_and_spectrum<B>(
  f: &mut Frame<B>,
  app: &App,
  area: Rect,
  border_style: Style,
  fullscreen: bool,
) where
  B: Backend,
{
  let constraints = if fullscreen {
    [Constraint::Percentage(52), Constraint::Percentage(48)]
  } else {
    [Constraint::Percentage(56), Constraint::Percentage(44)]
  };

  let chunks = Layout::default()
    .direction(Direction::Vertical)
    .constraints(constraints.as_ref())
    .split(area);

  draw_lyrics_box(f, app, chunks[0], border_style, fullscreen);
  draw_spectrum_box(f, app, chunks[1], border_style);
}

fn draw_lyrics_box<B>(
  f: &mut Frame<B>,
  app: &App,
  area: Rect,
  border_style: Style,
  fullscreen: bool,
) where
  B: Backend,
{
  let (title_text, subtitle) = match &app.current_playback_context {
    Some(ctx) => match &ctx.item {
      Some(PlayingItem::Track(track)) => {
        let artists = track
          .artists
          .iter()
          .map(|a| a.name.as_str())
          .collect::<Vec<_>>()
          .join(", ");
        let hint = if fullscreen {
          "Now Playing & Lyrics (Esc para volver)"
        } else {
          "Now Playing & Lyrics (v: pantalla completa)"
        };
        (
          hint.to_string(),
          Some(format!("♪ {} — {}  [{}]", track.name, artists, track.album.name)),
        )
      }
      Some(PlayingItem::Episode(ep)) => (
        "Now Playing".to_string(),
        Some(format!("🎙 {} — {}", ep.name, ep.show.name)),
      ),
      None => ("Welcome!".to_string(), None),
    },
    None => ("Welcome!".to_string(), None),
  };

  let block = Block::default()
    .title(Span::styled(title_text, border_style))
    .borders(Borders::ALL)
    .border_style(border_style);

  let inner = block.inner(area);
  f.render_widget(block, area);

  if inner.height < 2 || inner.width < 10 {
    return;
  }

  let track_header = match subtitle {
    Some(s) => s,
    None => {
      // Nothing playing: show classic ASCII banner
      let mut banner = Text::from(BANNER);
      banner.patch_style(Style::default().fg(app.user_config.theme.banner));
      let p = Paragraph::new(banner).alignment(Alignment::Center);
      f.render_widget(p, inner);
      return;
    }
  };

  let inner_chunks = Layout::default()
    .direction(Direction::Vertical)
    .constraints([Constraint::Length(2), Constraint::Min(1)].as_ref())
    .split(inner);

  let header = Paragraph::new(Spans::from(vec![Span::styled(
    track_header,
    Style::default()
      .fg(Color::LightCyan)
      .add_modifier(Modifier::BOLD),
  )]))
  .alignment(Alignment::Center)
  .wrap(Wrap { trim: true });
  f.render_widget(header, inner_chunks[0]);

  let lyrics_area = inner_chunks[1];
  let visible_rows = lyrics_area.height as usize;

  match &app.lyrics {
    LyricsStatus::Synced(lines) => {
      let active_idx = active_lyric_index(lines, app.song_progress_ms);
      let focus = active_idx.unwrap_or(0);
      let half = visible_rows / 2;
      let start = focus.saturating_sub(half);
      let end = (start + visible_rows).min(lines.len());

      let mut spans = Vec::with_capacity(end.saturating_sub(start));
      for idx in start..end {
        let text = if lines[idx].text.is_empty() {
          "· · ·".to_string()
        } else {
          lines[idx].text.clone()
        };

        let line_span = if Some(idx) == active_idx {
          Spans::from(vec![
            Span::styled(
              "▸ ",
              Style::default()
                .fg(Color::LightMagenta)
                .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
              text,
              Style::default()
                .fg(Color::LightCyan)
                .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
              " ◂",
              Style::default()
                .fg(Color::LightMagenta)
                .add_modifier(Modifier::BOLD),
            ),
          ])
        } else if active_idx.map(|a| idx < a).unwrap_or(false) {
          Spans::from(Span::styled(text, Style::default().fg(Color::DarkGray)))
        } else {
          Spans::from(Span::styled(
            text,
            Style::default().fg(app.user_config.theme.text),
          ))
        };
        spans.push(line_span);
      }

      let p = Paragraph::new(spans)
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true });
      f.render_widget(p, lyrics_area);
    }
    LyricsStatus::Plain(lines) => {
      let spans: Vec<Spans> = lines
        .iter()
        .map(|l| Spans::from(Span::styled(l.clone(), Style::default().fg(app.user_config.theme.text))))
        .collect();
      let p = Paragraph::new(spans)
        .alignment(Alignment::Center)
        .scroll((app.home_scroll, 0))
        .wrap(Wrap { trim: true });
      f.render_widget(p, lyrics_area);
    }
    LyricsStatus::Loading => {
      let p = Paragraph::new(Spans::from(Span::styled(
        "Buscando letra sincronizada...",
        Style::default().fg(Color::DarkGray),
      )))
      .alignment(Alignment::Center);
      f.render_widget(p, lyrics_area);
    }
    LyricsStatus::NotFound => {
      let mut banner = Text::from(BANNER);
      banner.patch_style(Style::default().fg(app.user_config.theme.banner));
      let mut lines = banner.lines;
      lines.push(Spans::from(Span::raw("")));
      lines.push(Spans::from(Span::styled(
        "(Sin letra disponible en lrclib.net para esta canción)",
        Style::default().fg(Color::DarkGray),
      )));
      let p = Paragraph::new(lines).alignment(Alignment::Center);
      f.render_widget(p, lyrics_area);
    }
    LyricsStatus::Idle => {
      let mut banner = Text::from(BANNER);
      banner.patch_style(Style::default().fg(app.user_config.theme.banner));
      let p = Paragraph::new(banner).alignment(Alignment::Center);
      f.render_widget(p, lyrics_area);
    }
  }
}

fn draw_spectrum_box<B>(f: &mut Frame<B>, app: &App, area: Rect, border_style: Style)
where
  B: Backend,
{
  let snap = app.visualizer.snapshot();
  let tick_rate = app.user_config.behavior.tick_rate_milliseconds.max(1);
  let fps = 1000 / tick_rate;
  let status = if snap.wasapi_active {
    format!("WASAPI {}kHz · {} FPS", snap.sample_rate / 1000, fps)
  } else {
    format!("Esperando audio · {} FPS", fps)
  };

  let title = format!("Spectrum (Hz) | {}", status);
  let block = Block::default()
    .title(Span::styled(title, border_style))
    .borders(Borders::ALL)
    .border_style(border_style);

  let inner = block.inner(area);
  f.render_widget(block, area);

  let widget = SpectrumWidget {
    bars: snap.bars,
    peaks: snap.peaks,
  };
  f.render_widget(widget, inner);
}
