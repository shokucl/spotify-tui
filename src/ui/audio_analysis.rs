use super::{util, visualizer};
use crate::app::App;
use tui::{
  backend::Backend,
  layout::{Constraint, Direction, Layout},
  style::Style,
  Frame,
};

pub fn draw<B>(f: &mut Frame<B>, app: &App)
where
  B: Backend,
{
  let margin = util::get_main_layout_margin(app);

  let chunks = Layout::default()
    .direction(Direction::Vertical)
    .constraints([Constraint::Percentage(100)].as_ref())
    .margin(margin)
    .split(f.size());

  let border_style = Style::default().fg(app.user_config.theme.active);
  visualizer::draw_lyrics_and_spectrum(f, app, chunks[0], border_style, true);
}
