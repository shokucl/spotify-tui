use super::common_key_events;
use crate::{app::App, event::Key};

pub fn handler(key: Key, app: &mut App) {
  match key {
    k if common_key_events::down_event(k) => {
      app.home_scroll = app.home_scroll.saturating_add(1);
    }
    k if common_key_events::up_event(k) => {
      app.home_scroll = app.home_scroll.saturating_sub(1);
    }
    _ => {}
  }
}
