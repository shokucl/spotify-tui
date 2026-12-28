use crate::user_config::KeyBindings;

pub fn get_help_docs(key_bindings: &KeyBindings) -> Vec<Vec<String>> {
  vec![
    vec![
      String::from("Scroll down to next result page"),
      key_bindings.next_page.to_string(),
      String::from("Pagination"),
    ],
    vec![
      String::from("Scroll up to previous result page"),
      key_bindings.previous_page.to_string(),
      String::from("Pagination"),
    ],
    vec![
      String::from("Jump to start of playlist / episodes"),
      key_bindings.jump_to_start.to_string(),
      String::from("Pagination"),
    ],
    vec![
      String::from("Jump to end of playlist / episodes"),
      key_bindings.jump_to_end.to_string(),
      String::from("Pagination"),
    ],
    vec![
      String::from("Jump to currently playing album / show"),
      key_bindings.jump_to_album.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Jump to currently playing artist's album list"),
      key_bindings.jump_to_artist_album.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Jump to current play context"),
      key_bindings.jump_to_context.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Increase volume by 10%"),
      key_bindings.increase_volume.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Decrease volume by 10%"),
      key_bindings.decrease_volume.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Skip to next track"),
      key_bindings.next_track.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Skip to previous track (or restart if >= 3s)"),
      key_bindings.previous_track.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Seek backwards 5 seconds"),
      key_bindings.seek_backwards.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Seek forwards 5 seconds"),
      key_bindings.seek_forwards.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Toggle shuffle"),
      key_bindings.shuffle.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Copy url to currently playing song/episode"),
      key_bindings.copy_song_url.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Copy url to currently playing album/show"),
      key_bindings.copy_album_url.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Cycle repeat mode"),
      key_bindings.repeat.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Move selection left"),
      String::from("h | <Left Arrow Key> | <Ctrl+b>"),
      String::from("General"),
    ],
    vec![
      String::from("Move selection down"),
      String::from("j | <Down Arrow Key> | <Ctrl+n>"),
      String::from("General"),
    ],
    vec![
      String::from("Move selection up"),
      String::from("k | <Up Arrow Key> | <Ctrl+p>"),
      String::from("General"),
    ],
    vec![
      String::from("Move selection right"),
      String::from("l | <Right Arrow Key> | <Ctrl+f>"),
      String::from("General"),
    ],
    vec![
      String::from("Move selection to top of list"),
      String::from("H"),
      String::from("General"),
    ],
    vec![
      String::from("Move selection to middle of list"),
      String::from("M"),
      String::from("General"),
    ],
    vec![
      String::from("Move selection to bottom of list"),
      String::from("L"),
      String::from("General"),
    ],
    vec![
      String::from("Enter input for search"),
      key_bindings.search.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Pause/Resume playback"),
      key_bindings.toggle_playback.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Enter active mode"),
      String::from("<Enter>"),
      String::from("General"),
    ],
    vec![
      String::from("Toggle fullscreen lyrics & audio spectrum"),
      key_bindings.audio_analysis.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Go to playbar only screen (basic view)"),
      key_bindings.basic_view.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Open help menu"),
      key_bindings.help.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Go back to previous view"),
      String::from("<Backspace>"),
      String::from("General"),
    ],
    vec![
      String::from("Go back or exit when nowhere left to back to"),
      key_bindings.back.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Quit application immediately"),
      String::from("<Ctrl+c>"),
      String::from("General"),
    ],
    vec![
      String::from("Select device to play music on"),
      key_bindings.manage_devices.to_string(),
      String::from("General"),
    ],
    vec![
      String::from("Enter hover mode / close fullscreen lyrics"),
      String::from("<Esc>"),
      String::from("Selected block"),
    ],
    vec![
      String::from("Save/unsave track in list, table or playbar"),
      String::from("s"),
      String::from("Selected block / Playbar"),
    ],
    vec![
      String::from("Start playback or enter album/artist/playlist"),
      key_bindings.submit.to_string(),
      String::from("Selected block"),
    ],
    vec![
      String::from("Play recommendations for song/artist"),
      String::from("r"),
      String::from("Selected block"),
    ],
    vec![
      String::from("Add track to queue"),
      key_bindings.add_item_to_queue.to_string(),
      String::from("Hovered over track"),
    ],
    vec![
      String::from("Scroll plain lyrics down / up"),
      String::from("j/k | <Down>/<Up> | <Ctrl+n>/<Ctrl+p>"),
      String::from("Home / Fullscreen lyrics"),
    ],
    vec![
      String::from("Play all tracks for artist"),
      String::from("e"),
      String::from("Library -> Artists"),
    ],
    vec![
      String::from("Unfollow artist"),
      String::from("D"),
      String::from("Artists / Artist / Search"),
    ],
    vec![
      String::from("Delete saved album"),
      String::from("D"),
      String::from("Albums / Artist / Search"),
    ],
    vec![
      String::from("Delete/unfollow saved playlist"),
      String::from("D"),
      String::from("Playlist / Search result"),
    ],
    vec![
      String::from("Delete/unfollow saved podcast"),
      String::from("D"),
      String::from("Podcasts / Show / Search"),
    ],
    vec![
      String::from("Follow artist, playlist, or podcast"),
      String::from("w"),
      String::from("Search result / Artist"),
    ],
    vec![
      String::from("Save (like) album to library"),
      String::from("w"),
      String::from("Search / Artist / Album"),
    ],
    vec![
      String::from("Save (follow) podcast show"),
      String::from("s"),
      String::from("Selected Show"),
    ],
    vec![
      String::from("Play random song in playlist / liked songs"),
      String::from("S"),
      String::from("Selected Playlist"),
    ],
    vec![
      String::from("Toggle sort order of podcast episodes"),
      String::from("S"),
      String::from("Selected Show"),
    ],
    vec![
      String::from("Search with input text (or open Spotify URL)"),
      String::from("<Enter>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Move cursor one space left"),
      String::from("<Left Arrow Key> | <Ctrl+b>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Move cursor one space right"),
      String::from("<Right Arrow Key> | <Ctrl+f>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Jump to start of input"),
      String::from("<Home> | <Ctrl+a>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Jump to end of input"),
      String::from("<End> | <Ctrl+e>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Delete character before cursor"),
      String::from("<Backspace> | <Ctrl+h>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Delete character at cursor"),
      String::from("<Delete> | <Ctrl+d>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Delete entire input"),
      String::from("<Ctrl+l>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Delete text from cursor to start of input"),
      String::from("<Ctrl+u>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Delete text from cursor to end of input"),
      String::from("<Ctrl+k>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Delete previous word"),
      String::from("<Ctrl+w>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Escape from the input back to hovered block"),
      String::from("<Esc>"),
      String::from("Search input"),
    ],
    vec![
      String::from("Next page in help menu"),
      format!("j | <Down> | <Ctrl+n> | {}", key_bindings.next_page),
      String::from("Help menu"),
    ],
    vec![
      String::from("Previous page in help menu"),
      format!("k | <Up> | <Ctrl+p> | {}", key_bindings.previous_page),
      String::from("Help menu"),
    ],
    vec![
      String::from("Switch Ok / Cancel option"),
      String::from("<Left Arrow Key> | <Right Arrow Key>"),
      String::from("Confirmation dialog"),
    ],
    vec![
      String::from("Confirm selected option"),
      String::from("<Enter>"),
      String::from("Confirmation dialog"),
    ],
    vec![
      String::from("Cancel dialog"),
      String::from("<Esc> | q | <Backspace>"),
      String::from("Confirmation dialog"),
    ],
  ]
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::user_config::UserConfig;

  #[test]
  fn all_configurable_keybindings_are_documented_in_help() {
    let keys = UserConfig::new().keys;
    let docs = get_help_docs(&keys);
    let events: Vec<&str> = docs.iter().map(|row| row[1].as_str()).collect();

    let expected = [
      keys.back.to_string(),
      keys.next_page.to_string(),
      keys.previous_page.to_string(),
      keys.jump_to_start.to_string(),
      keys.jump_to_end.to_string(),
      keys.jump_to_album.to_string(),
      keys.jump_to_artist_album.to_string(),
      keys.jump_to_context.to_string(),
      keys.manage_devices.to_string(),
      keys.decrease_volume.to_string(),
      keys.increase_volume.to_string(),
      keys.toggle_playback.to_string(),
      keys.seek_backwards.to_string(),
      keys.seek_forwards.to_string(),
      keys.next_track.to_string(),
      keys.previous_track.to_string(),
      keys.help.to_string(),
      keys.shuffle.to_string(),
      keys.repeat.to_string(),
      keys.search.to_string(),
      keys.submit.to_string(),
      keys.copy_song_url.to_string(),
      keys.copy_album_url.to_string(),
      keys.audio_analysis.to_string(),
      keys.basic_view.to_string(),
      keys.add_item_to_queue.to_string(),
    ];

    for key_str in &expected {
      assert!(
        events.iter().any(|e| e.contains(key_str.as_str())),
        "Keybinding `{}` is missing from help docs",
        key_str
      );
    }

    for row in &docs {
      assert_eq!(row.len(), 3, "Help row must have 3 columns: {:?}", row);
      assert!(
        row[0].len() < 50,
        "Help description exceeds 49 chars ({}): {}",
        row[0].len(),
        row[0]
      );
      assert!(
        row[1].len() < 40,
        "Help event exceeds 39 chars ({}): {}",
        row[1].len(),
        row[1]
      );
    }
  }
}
