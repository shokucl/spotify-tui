mod album_list;
mod album_tracks;
mod analysis;
mod artist;
mod artists;
mod basic_view;
mod common_key_events;
mod dialog;
mod empty;
mod episode_table;
mod error_screen;
mod help_menu;
mod home;
mod input;
mod library;
mod made_for_you;
mod playbar;
mod playlist;
mod podcasts;
mod recently_played;
mod search_results;
mod select_device;
mod track_table;

use super::app::{ActiveBlock, App, ArtistBlock, RouteId, SearchResultBlock};
use crate::event::Key;
use crate::network::IoEvent;
use rspotify::model::{context::CurrentlyPlaybackContext, PlayingItem};

pub use input::handler as input_handler;

pub fn handle_app(key: Key, app: &mut App) {
  // First handle any global event and then move to block event
  match key {
    Key::Esc => {
      handle_escape(app);
    }
    Key::Backspace => {
      handle_backspace(app);
    }
    _ if key == app.user_config.keys.jump_to_album => {
      handle_jump_to_album(app);
    }
    _ if key == app.user_config.keys.jump_to_artist_album => {
      handle_jump_to_artist_album(app);
    }
    _ if key == app.user_config.keys.jump_to_context => {
      handle_jump_to_context(app);
    }
    _ if key == app.user_config.keys.manage_devices => {
      app.dispatch(IoEvent::GetDevices);
    }
    _ if key == app.user_config.keys.decrease_volume => {
      app.decrease_volume();
    }
    _ if key == app.user_config.keys.increase_volume => {
      app.increase_volume();
    }
    // Press space to toggle playback
    _ if key == app.user_config.keys.toggle_playback => {
      app.toggle_playback();
    }
    _ if key == app.user_config.keys.seek_backwards => {
      app.seek_backwards();
    }
    _ if key == app.user_config.keys.seek_forwards => {
      app.seek_forwards();
    }
    _ if key == app.user_config.keys.next_track => {
      app.dispatch(IoEvent::NextTrack);
    }
    _ if key == app.user_config.keys.previous_track => {
      app.previous_track();
    }
    _ if key == app.user_config.keys.help => {
      app.set_current_route_state(Some(ActiveBlock::HelpMenu), None);
    }

    _ if key == app.user_config.keys.shuffle => {
      app.shuffle();
    }
    _ if key == app.user_config.keys.repeat => {
      app.repeat();
    }
    _ if key == app.user_config.keys.search => {
      app.set_current_route_state(Some(ActiveBlock::Input), Some(ActiveBlock::Input));
    }
    _ if key == app.user_config.keys.copy_song_url => {
      app.copy_song_url();
    }
    _ if key == app.user_config.keys.copy_album_url => {
      app.copy_album_url();
    }
    _ if key == app.user_config.keys.audio_analysis => {
      app.get_audio_analysis();
    }
    _ if key == app.user_config.keys.basic_view => {
      app.push_navigation_stack(RouteId::BasicView, ActiveBlock::BasicView);
    }
    _ => handle_block_events(key, app),
  }
}

// Handle event for the current active block
fn handle_block_events(key: Key, app: &mut App) {
  let current_route = app.get_current_route();
  match current_route.active_block {
    ActiveBlock::Analysis => {
      analysis::handler(key, app);
    }
    ActiveBlock::ArtistBlock => {
      artist::handler(key, app);
    }
    ActiveBlock::Input => {
      input::handler(key, app);
    }
    ActiveBlock::MyPlaylists => {
      playlist::handler(key, app);
    }
    ActiveBlock::TrackTable => {
      track_table::handler(key, app);
    }
    ActiveBlock::EpisodeTable => {
      episode_table::handler(key, app);
    }
    ActiveBlock::HelpMenu => {
      help_menu::handler(key, app);
    }
    ActiveBlock::Error => {
      error_screen::handler(key, app);
    }
    ActiveBlock::SelectDevice => {
      select_device::handler(key, app);
    }
    ActiveBlock::SearchResultBlock => {
      search_results::handler(key, app);
    }
    ActiveBlock::Home => {
      home::handler(key, app);
    }
    ActiveBlock::AlbumList => {
      album_list::handler(key, app);
    }
    ActiveBlock::AlbumTracks => {
      album_tracks::handler(key, app);
    }
    ActiveBlock::Library => {
      library::handler(key, app);
    }
    ActiveBlock::Empty => {
      empty::handler(key, app);
    }
    ActiveBlock::RecentlyPlayed => {
      recently_played::handler(key, app);
    }
    ActiveBlock::Artists => {
      artists::handler(key, app);
    }
    ActiveBlock::MadeForYou => {
      made_for_you::handler(key, app);
    }
    ActiveBlock::Podcasts => {
      podcasts::handler(key, app);
    }
    ActiveBlock::PlayBar => {
      playbar::handler(key, app);
    }
    ActiveBlock::BasicView => {
      basic_view::handler(key, app);
    }
    ActiveBlock::Dialog(_) => {
      dialog::handler(key, app);
    }
  }
}

fn handle_backspace(app: &mut App) {
  if app.get_current_route().active_block == ActiveBlock::HelpMenu {
    app.set_current_route_state(Some(ActiveBlock::Empty), None);
  } else {
    app.pop_navigation_stack();
  }
}

fn handle_escape(app: &mut App) {
  match app.get_current_route().active_block {
    ActiveBlock::SearchResultBlock => {
      app.search_results.selected_block = SearchResultBlock::Empty;
    }
    ActiveBlock::ArtistBlock => {
      if let Some(artist) = &mut app.artist {
        artist.artist_selected_block = ArtistBlock::Empty;
      }
    }
    ActiveBlock::Error => {
      app.pop_navigation_stack();
    }
    ActiveBlock::Dialog(_) => {
      app.pop_navigation_stack();
    }
    ActiveBlock::Analysis => {
      app.pop_navigation_stack();
    }
    // SelectDevice is a global view that has no active/inactive distinction so do nothing
    ActiveBlock::SelectDevice => {}
    _ => {
      app.set_current_route_state(Some(ActiveBlock::Empty), None);
    }
  }
}

fn handle_jump_to_context(app: &mut App) {
  if let Some(current_playback_context) = &app.current_playback_context {
    if let Some(play_context) = current_playback_context.context.clone() {
      match play_context._type {
        rspotify::senum::Type::Album => handle_jump_to_album(app),
        rspotify::senum::Type::Artist => handle_jump_to_artist_album(app),
        rspotify::senum::Type::Playlist => {
          app.dispatch(IoEvent::GetPlaylistTracks(play_context.uri, 0))
        }
        _ => {}
      }
    }
  }
}

fn handle_jump_to_album(app: &mut App) {
  if let Some(CurrentlyPlaybackContext {
    item: Some(item), ..
  }) = app.current_playback_context.to_owned()
  {
    match item {
      PlayingItem::Track(track) => {
        app.dispatch(IoEvent::GetAlbumTracks(Box::new(track.album)));
      }
      PlayingItem::Episode(episode) => {
        app.dispatch(IoEvent::GetShowEpisodes(Box::new(episode.show)));
      }
    };
  }
}

// NOTE: this only finds the first artist of the song and jumps to their albums
fn handle_jump_to_artist_album(app: &mut App) {
  if let Some(CurrentlyPlaybackContext {
    item: Some(item), ..
  }) = app.current_playback_context.to_owned()
  {
    match item {
      PlayingItem::Track(track) => {
        if let Some(artist) = track.artists.first() {
          if let Some(artist_id) = artist.id.clone() {
            app.get_artist(artist_id, artist.name.clone());
            app.push_navigation_stack(RouteId::Artist, ActiveBlock::ArtistBlock);
          }
        }
      }
      PlayingItem::Episode(_episode) => {
        // Do nothing for episode (yet!)
      }
    }
  };
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn test_backspace_from_search_returns_to_home_lobby() {
    let mut app = App::default();
    assert_eq!(app.get_current_route().id, RouteId::Home);

    // Open search input from Home
    handle_app(app.user_config.keys.search, &mut app);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Input);

    // Type a query and submit search
    app.input = "daft punk".chars().collect();
    app.input_idx = app.input.len();
    app.input_cursor_position = app.input.len() as u16;
    input_handler(Key::Enter, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Search);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::SearchResultBlock
    );

    // Press Backspace to go back to Home lobby (not stuck in Input)
    handle_app(Key::Backspace, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Home);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Empty);
    assert_eq!(app.get_current_route().hovered_block, ActiveBlock::Library);

    // Pressing Backspace again on Home stays safely on Home
    handle_app(Key::Backspace, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Home);
  }

  #[test]
  fn test_backspace_after_repeated_search_returns_to_home() {
    let mut app = App::default();

    // First search
    handle_app(app.user_config.keys.search, &mut app);
    app.input = "song one".chars().collect();
    input_handler(Key::Enter, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Search);

    // Second search while already on Search route
    handle_app(app.user_config.keys.search, &mut app);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Input);
    app.input = "song two".chars().collect();
    input_handler(Key::Enter, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Search);
    assert_eq!(
      app.get_current_route().active_block,
      ActiveBlock::SearchResultBlock
    );

    // Backspace goes straight back to Home
    handle_app(Key::Backspace, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Home);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Empty);
  }

  #[test]
  fn test_backspace_closes_help_menu() {
    let mut app = App::default();

    handle_app(app.user_config.keys.help, &mut app);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::HelpMenu);

    handle_app(Key::Backspace, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Home);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Empty);
  }

  #[test]
  fn test_esc_closes_fullscreen_lyrics_analysis_view() {
    let mut app = App::default();
    assert_eq!(app.get_current_route().id, RouteId::Home);

    handle_app(app.user_config.keys.audio_analysis, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Analysis);
    assert_eq!(app.get_current_route().active_block, ActiveBlock::Analysis);

    handle_app(Key::Esc, &mut app);
    assert_eq!(app.get_current_route().id, RouteId::Home);
  }
}
