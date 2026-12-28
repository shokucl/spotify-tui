use crate::app::{
  ActiveBlock, AlbumTableContext, App, Artist, ArtistBlock, EpisodeTableContext, RouteId,
  ScrollableResultPages, SelectedAlbum, SelectedFullAlbum, SelectedFullShow, SelectedShow,
  TrackTableContext, AUTH_REFRESH_RETRY_BACKOFF_SECS, DEFAULT_LARGE_SEARCH_LIMIT,
  DEFAULT_SMALL_SEARCH_LIMIT,
};
use crate::config::ClientConfig;
use crate::lyrics::{fetch_lyrics, LyricsStatus};
use anyhow::anyhow;
use rspotify::{
  client::{rate_limit_retry_after, ClientError, Spotify},
  model::{
    album::SimplifiedAlbum,
    artist::FullArtist,
    offset::for_position,
    playlist::SimplifiedPlaylist,
    recommend::Recommendations,
    search::SearchResult,
    show::SimplifiedShow,
    track::FullTrack,
    PlayingItem,
  },
  oauth2::{SpotifyClientCredentials, SpotifyOAuth, TokenInfo},
  senum::{AdditionalType, Country, RepeatState, SearchType},
};
use serde_json::{map::Map, Value};
use std::{
  collections::{HashMap, HashSet},
  sync::Arc,
  time::{Duration, Instant, SystemTime},
};
use tokio::sync::Mutex;
use tokio::try_join;

const DEFAULT_RATE_LIMIT_RETRY_SECS: u64 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApiEndpoint {
  PlaybackState,
  PlaybackControl,
  Devices,
  LibraryContains,
  LibraryModify,
  UserProfile,
  Playlists,
  PlaylistTracks,
  SavedTracks,
  SavedAlbums,
  SavedShows,
  FollowedArtists,
  RecentlyPlayed,
  Search,
  Artist,
  Album,
  Track,
  Show,
  Recommendations,
  AudioAnalysis,
}

fn parse_rate_limit_from_message(msg: &str) -> Option<Duration> {
  if msg.contains("Exceeded API request limit")
    || msg.contains("error code 429")
    || msg.contains("429 Too Many Requests")
  {
    if let Some(rest) = msg.split("please wait ").nth(1) {
      if let Some(secs_str) = rest.split_whitespace().next() {
        if let Ok(secs) = secs_str.parse::<u64>() {
          return Some(Duration::from_secs(secs.max(1)));
        }
      }
    }
    return Some(Duration::from_secs(DEFAULT_RATE_LIMIT_RETRY_SECS));
  }
  None
}

fn extract_rate_limit_retry_after(
  err: &impl std::fmt::Display,
  typed: Option<Option<usize>>,
) -> Option<Duration> {
  if let Some(retry_after) = typed {
    let secs = retry_after
      .map(|s| (s as u64).max(1))
      .unwrap_or(DEFAULT_RATE_LIMIT_RETRY_SECS);
    return Some(Duration::from_secs(secs));
  }
  parse_rate_limit_from_message(&err.to_string())
}

fn rate_limit_remaining_at(retry_after: Option<Instant>, now: Instant) -> Option<Duration> {
  match retry_after {
    Some(until) if now < until => Some(until - now),
    _ => None,
  }
}

#[cfg(test)]
fn is_rate_limited_at(retry_after: Option<Instant>, now: Instant) -> bool {
  rate_limit_remaining_at(retry_after, now).is_some()
}

fn should_fetch_playback_track_saved_status(
  last_playback_track_id: &mut Option<String>,
  track_id: &str,
  liked_tracks_cache: &HashMap<String, bool>,
  is_library_contains_rate_limited: bool,
) -> (Option<bool>, bool) {
  let track_changed = last_playback_track_id.as_deref() != Some(track_id);
  *last_playback_track_id = Some(track_id.to_string());

  if let Some(&is_liked) = liked_tracks_cache.get(track_id) {
    (Some(is_liked), false)
  } else if track_changed && !is_library_contains_rate_limited {
    (None, true)
  } else {
    (None, false)
  }
}

fn partition_cached_track_ids(
  ids: &[String],
  cache: &HashMap<String, bool>,
) -> (Vec<(String, bool)>, Vec<String>) {
  let mut cached = Vec::new();
  let mut uncached = Vec::new();
  let mut seen_uncached = HashSet::new();

  for id in ids {
    if let Some(&is_liked) = cache.get(id) {
      cached.push((id.clone(), is_liked));
    } else if seen_uncached.insert(id.clone()) {
      uncached.push(id.clone());
    }
  }

  (cached, uncached)
}

const MAX_PLAYBACK_URIS: usize = 100;
const PLAYBACK_HISTORY_WINDOW: usize = 20;

fn parse_offset_from_next_url(next: &str) -> Option<u32> {
  let query = next.split('?').nth(1)?;
  for pair in query.split('&') {
    let mut parts = pair.splitn(2, '=');
    if parts.next() == Some("offset") {
      if let Some(val) = parts.next() {
        if let Ok(offset) = val.parse::<u32>() {
          return Some(offset);
        }
      }
    }
  }
  None
}

fn next_page_offset(
  current_offset: u32,
  limit: u32,
  items_len: usize,
  total: u32,
  next: Option<&str>,
) -> Option<u32> {
  let next_url = next?;
  let step = limit.max(items_len as u32).max(1);
  let candidate =
    parse_offset_from_next_url(next_url).unwrap_or_else(|| current_offset.saturating_add(step));
  if candidate <= current_offset || (total > 0 && candidate >= total) {
    None
  } else {
    Some(candidate)
  }
}

fn next_artist_cursor(
  current_after: Option<&str>,
  next_url: Option<&str>,
  cursor_after: Option<&str>,
  last_item_id: Option<&str>,
  items_len: usize,
) -> Option<String> {
  if items_len == 0 || next_url.is_none() {
    return None;
  }
  let candidate = cursor_after
    .filter(|s| !s.is_empty())
    .or_else(|| last_item_id.filter(|s| !s.is_empty()))?;
  if current_after == Some(candidate) {
    None
  } else {
    Some(candidate.to_string())
  }
}

fn slice_playback_uris(
  uris: Vec<String>,
  selected_index: usize,
  max_uris: usize,
) -> (Vec<String>, usize) {
  if uris.is_empty() || max_uris == 0 {
    return (uris, 0);
  }
  let idx = selected_index.min(uris.len() - 1);
  if uris.len() <= max_uris {
    return (uris, idx);
  }
  let max_start = uris.len().saturating_sub(max_uris);
  let start = idx.saturating_sub(PLAYBACK_HISTORY_WINDOW).min(max_start);
  let end = (start + max_uris).min(uris.len());
  (uris[start..end].to_vec(), idx - start)
}

#[derive(Debug)]
pub enum IoEvent {
  GetCurrentPlayback,
  RefreshAuthentication,
  GetPlaylists,
  GetPlaylistsPage(u32),
  GetDevices,
  GetSearchResults(String, Option<Country>),
  SetTracksToTable(Vec<FullTrack>),
  GetMadeForYouPlaylistTracks(String, u32),
  GetPlaylistTracks(String, u32),
  GetCurrentSavedTracks(Option<u32>),
  StartPlayback(Option<String>, Option<Vec<String>>, Option<usize>),
  UpdateSearchLimits(u32, u32),
  Seek(u32),
  NextTrack,
  PreviousTrack,
  Shuffle(bool),
  Repeat(RepeatState),
  PausePlayback,
  ChangeVolume(u8),
  GetArtist(String, String, Option<Country>),
  GetAlbumTracks(Box<SimplifiedAlbum>),
  GetAlbumTracksPage(String, u32),
  GetRecommendationsForSeed(
    Option<Vec<String>>,
    Option<Vec<String>>,
    Box<Option<FullTrack>>,
    Option<Country>,
  ),
  GetCurrentUserSavedAlbums(Option<u32>),
  CurrentUserSavedAlbumsContains(Vec<String>),
  CurrentUserSavedAlbumDelete(String),
  CurrentUserSavedAlbumAdd(String),
  UserUnfollowArtists(Vec<String>),
  UserFollowArtists(Vec<String>),
  UserFollowPlaylist(String, String, Option<bool>),
  UserUnfollowPlaylist(String, String),
  MadeForYouSearchAndAdd(String, Option<Country>),
  GetAudioAnalysis(String),
  GetUser,
  ToggleSaveTrack(String),
  GetRecommendationsForTrackId(String, Option<Country>),
  GetRecentlyPlayed,
  GetFollowedArtists(Option<String>),
  SetArtistsToTable(Vec<FullArtist>),
  UserArtistFollowCheck(Vec<String>),
  GetAlbum(String),
  TransferPlaybackToDevice(String),
  GetAlbumForTrack(String),
  CurrentUserSavedTracksContains(Vec<String>),
  GetCurrentUserSavedShows(Option<u32>),
  CurrentUserSavedShowsContains(Vec<String>),
  CurrentUserSavedShowDelete(String),
  CurrentUserSavedShowAdd(String),
  GetShowEpisodes(Box<SimplifiedShow>),
  GetShow(String),
  GetCurrentShowEpisodes(String, Option<u32>),
  AddItemToQueue(String),
  GetLyrics {
    track_id: String,
    artist: String,
    track: String,
    album: String,
    duration_ms: u32,
  },
}

pub fn get_spotify(token_info: TokenInfo) -> (Spotify, SystemTime) {
  let token_expiry = {
    if let Some(expires_at) = token_info.expires_at {
      SystemTime::UNIX_EPOCH
        + Duration::from_secs(expires_at as u64)
        // Set 10 seconds early
        - Duration::from_secs(10)
    } else {
      SystemTime::now()
    }
  };

  let client_credential = SpotifyClientCredentials::default()
    .token_info(token_info)
    .build();

  let spotify = Spotify::default()
    .client_credentials_manager(client_credential)
    .build();

  (spotify, token_expiry)
}

#[derive(Clone)]
pub struct Network<'a> {
  oauth: SpotifyOAuth,
  pub spotify: Spotify,
  large_search_limit: u32,
  small_search_limit: u32,
  pub client_config: ClientConfig,
  pub app: &'a Arc<Mutex<App>>,
  liked_tracks_cache: HashMap<String, bool>,
  saved_albums_cache: HashMap<String, bool>,
  followed_artists_cache: HashMap<String, bool>,
  saved_shows_cache: HashMap<String, bool>,
  last_playback_track_id: Option<String>,
  endpoint_retry_after: HashMap<ApiEndpoint, Instant>,
  expected_saved_tracks_offset: Option<u32>,
  expected_playlists_offset: Option<u32>,
  expected_saved_albums_offset: Option<u32>,
  expected_saved_shows_offset: Option<u32>,
  expected_followed_artists_after: Option<String>,
  active_playlist_fetch: Option<(String, u32)>,
  active_made_for_you_fetch: Option<(String, u32)>,
  active_show_episodes_fetch: Option<(String, u32)>,
  active_album_tracks_fetch: Option<(String, u32)>,
}

impl<'a> Network<'a> {
  pub fn new(
    oauth: SpotifyOAuth,
    spotify: Spotify,
    client_config: ClientConfig,
    app: &'a Arc<Mutex<App>>,
  ) -> Self {
    Network {
      oauth,
      spotify,
      large_search_limit: DEFAULT_LARGE_SEARCH_LIMIT,
      small_search_limit: DEFAULT_SMALL_SEARCH_LIMIT,
      client_config,
      app,
      liked_tracks_cache: HashMap::new(),
      saved_albums_cache: HashMap::new(),
      followed_artists_cache: HashMap::new(),
      saved_shows_cache: HashMap::new(),
      last_playback_track_id: None,
      endpoint_retry_after: HashMap::new(),
      expected_saved_tracks_offset: None,
      expected_playlists_offset: None,
      expected_saved_albums_offset: None,
      expected_saved_shows_offset: None,
      expected_followed_artists_after: None,
      active_playlist_fetch: None,
      active_made_for_you_fetch: None,
      active_show_episodes_fetch: None,
      active_album_tracks_fetch: None,
    }
  }

  fn endpoint_rate_limit_remaining(&mut self, endpoint: ApiEndpoint) -> Option<Duration> {
    let now = Instant::now();
    if let Some(remaining) =
      rate_limit_remaining_at(self.endpoint_retry_after.get(&endpoint).copied(), now)
    {
      Some(remaining)
    } else {
      self.endpoint_retry_after.remove(&endpoint);
      None
    }
  }

  fn is_endpoint_rate_limited(&mut self, endpoint: ApiEndpoint) -> bool {
    self.endpoint_rate_limit_remaining(endpoint).is_some()
  }

  fn record_endpoint_rate_limit(&mut self, endpoint: ApiEndpoint, retry_after: Duration) {
    let until = Instant::now() + retry_after;
    match self.endpoint_retry_after.get(&endpoint).copied() {
      Some(existing) if existing > until => {}
      _ => {
        self.endpoint_retry_after.insert(endpoint, until);
      }
    }
  }

  fn is_library_contains_rate_limited(&mut self) -> bool {
    self.is_endpoint_rate_limited(ApiEndpoint::LibraryContains)
  }

  fn sync_liked_status_in_app(app: &mut App, track_id: &str, is_liked: bool) {
    if is_liked {
      app.liked_song_ids_set.insert(track_id.to_string());
    } else {
      app.liked_song_ids_set.remove(track_id);
    }
  }

  fn cache_liked_track(&mut self, app: &mut App, track_id: String, is_liked: bool) {
    Self::sync_liked_status_in_app(app, &track_id, is_liked);
    self.liked_tracks_cache.insert(track_id, is_liked);
  }

  fn sync_saved_album_in_app(app: &mut App, album_id: &str, is_saved: bool) {
    if is_saved {
      app.saved_album_ids_set.insert(album_id.to_string());
    } else {
      app.saved_album_ids_set.remove(album_id);
    }
  }

  fn cache_saved_album(&mut self, app: &mut App, album_id: String, is_saved: bool) {
    Self::sync_saved_album_in_app(app, &album_id, is_saved);
    self.saved_albums_cache.insert(album_id, is_saved);
  }

  fn sync_followed_artist_in_app(app: &mut App, artist_id: &str, is_followed: bool) {
    if is_followed {
      app.followed_artist_ids_set.insert(artist_id.to_string());
    } else {
      app.followed_artist_ids_set.remove(artist_id);
    }
  }

  fn cache_followed_artist(&mut self, app: &mut App, artist_id: String, is_followed: bool) {
    Self::sync_followed_artist_in_app(app, &artist_id, is_followed);
    self.followed_artists_cache.insert(artist_id, is_followed);
  }

  fn sync_saved_show_in_app(app: &mut App, show_id: &str, is_saved: bool) {
    if is_saved {
      app.saved_show_ids_set.insert(show_id.to_string());
    } else {
      app.saved_show_ids_set.remove(show_id);
    }
  }

  fn cache_saved_show(&mut self, app: &mut App, show_id: String, is_saved: bool) {
    Self::sync_saved_show_in_app(app, &show_id, is_saved);
    self.saved_shows_cache.insert(show_id, is_saved);
  }

  fn apply_cached_tracks_and_collect_missing(
    &self,
    app: &mut App,
    ids: &[String],
  ) -> Vec<String> {
    let (cached, uncached) = partition_cached_track_ids(ids, &self.liked_tracks_cache);
    for (id, is_liked) in cached {
      Self::sync_liked_status_in_app(app, &id, is_liked);
    }
    uncached
  }

  fn apply_cached_albums_and_collect_missing(
    &self,
    app: &mut App,
    ids: &[String],
  ) -> Vec<String> {
    let (cached, uncached) = partition_cached_track_ids(ids, &self.saved_albums_cache);
    for (id, is_saved) in cached {
      Self::sync_saved_album_in_app(app, &id, is_saved);
    }
    uncached
  }

  fn apply_cached_artists_and_collect_missing(
    &self,
    app: &mut App,
    ids: &[String],
  ) -> Vec<String> {
    let (cached, uncached) = partition_cached_track_ids(ids, &self.followed_artists_cache);
    for (id, is_followed) in cached {
      Self::sync_followed_artist_in_app(app, &id, is_followed);
    }
    uncached
  }

  fn apply_cached_shows_and_collect_missing(
    &self,
    app: &mut App,
    ids: &[String],
  ) -> Vec<String> {
    let (cached, uncached) = partition_cached_track_ids(ids, &self.saved_shows_cache);
    for (id, is_saved) in cached {
      Self::sync_saved_show_in_app(app, &id, is_saved);
    }
    uncached
  }

  #[allow(clippy::cognitive_complexity)]
  pub async fn handle_network_event(&mut self, io_event: IoEvent) {
    match io_event {
      IoEvent::RefreshAuthentication => {
        self.refresh_authentication().await;
      }
      IoEvent::GetPlaylists => {
        self.get_current_user_playlists().await;
      }
      IoEvent::GetPlaylistsPage(offset) => {
        self.get_current_user_playlists_page(offset).await;
      }
      IoEvent::GetUser => {
        self.get_user().await;
      }
      IoEvent::GetDevices => {
        self.get_devices().await;
      }
      IoEvent::GetCurrentPlayback => {
        self.get_current_playback().await;
      }
      IoEvent::SetTracksToTable(full_tracks) => {
        self.set_tracks_to_table(full_tracks).await;
      }
      IoEvent::GetSearchResults(search_term, country) => {
        self.get_search_results(search_term, country).await;
      }
      IoEvent::GetMadeForYouPlaylistTracks(playlist_id, made_for_you_offset) => {
        self
          .get_made_for_you_playlist_tracks(playlist_id, made_for_you_offset)
          .await;
      }
      IoEvent::GetPlaylistTracks(playlist_id, playlist_offset) => {
        self.get_playlist_tracks(playlist_id, playlist_offset).await;
      }
      IoEvent::GetCurrentSavedTracks(offset) => {
        self.get_current_user_saved_tracks(offset).await;
      }
      IoEvent::StartPlayback(context_uri, uris, offset) => {
        self.start_playback(context_uri, uris, offset).await;
      }
      IoEvent::UpdateSearchLimits(large_search_limit, small_search_limit) => {
        self.large_search_limit = large_search_limit;
        self.small_search_limit = small_search_limit;
      }
      IoEvent::Seek(position_ms) => {
        self.seek(position_ms).await;
      }
      IoEvent::NextTrack => {
        self.next_track().await;
      }
      IoEvent::PreviousTrack => {
        self.previous_track().await;
      }
      IoEvent::Repeat(repeat_state) => {
        self.repeat(repeat_state).await;
      }
      IoEvent::PausePlayback => {
        self.pause_playback().await;
      }
      IoEvent::ChangeVolume(volume) => {
        self.change_volume(volume).await;
      }
      IoEvent::GetArtist(artist_id, input_artist_name, country) => {
        self.get_artist(artist_id, input_artist_name, country).await;
      }
      IoEvent::GetAlbumTracks(album) => {
        self.get_album_tracks(album).await;
      }
      IoEvent::GetAlbumTracksPage(album_id, offset) => {
        self.get_album_tracks_page(album_id, offset).await;
      }
      IoEvent::GetRecommendationsForSeed(seed_artists, seed_tracks, first_track, country) => {
        self
          .get_recommendations_for_seed(seed_artists, seed_tracks, first_track, country)
          .await;
      }
      IoEvent::GetCurrentUserSavedAlbums(offset) => {
        self.get_current_user_saved_albums(offset).await;
      }
      IoEvent::CurrentUserSavedAlbumsContains(album_ids) => {
        self.current_user_saved_albums_contains(album_ids).await;
      }
      IoEvent::CurrentUserSavedAlbumDelete(album_id) => {
        self.current_user_saved_album_delete(album_id).await;
      }
      IoEvent::CurrentUserSavedAlbumAdd(album_id) => {
        self.current_user_saved_album_add(album_id).await;
      }
      IoEvent::UserUnfollowArtists(artist_ids) => {
        self.user_unfollow_artists(artist_ids).await;
      }
      IoEvent::UserFollowArtists(artist_ids) => {
        self.user_follow_artists(artist_ids).await;
      }
      IoEvent::UserFollowPlaylist(playlist_owner_id, playlist_id, is_public) => {
        self
          .user_follow_playlist(playlist_owner_id, playlist_id, is_public)
          .await;
      }
      IoEvent::UserUnfollowPlaylist(user_id, playlist_id) => {
        self.user_unfollow_playlist(user_id, playlist_id).await;
      }
      IoEvent::MadeForYouSearchAndAdd(search_term, country) => {
        self.made_for_you_search_and_add(search_term, country).await;
      }
      IoEvent::GetAudioAnalysis(uri) => {
        self.get_audio_analysis(uri).await;
      }
      IoEvent::ToggleSaveTrack(track_id) => {
        self.toggle_save_track(track_id).await;
      }
      IoEvent::GetRecommendationsForTrackId(track_id, country) => {
        self
          .get_recommendations_for_track_id(track_id, country)
          .await;
      }
      IoEvent::GetRecentlyPlayed => {
        self.get_recently_played().await;
      }
      IoEvent::GetFollowedArtists(after) => {
        self.get_followed_artists(after).await;
      }
      IoEvent::SetArtistsToTable(full_artists) => {
        self.set_artists_to_table(full_artists).await;
      }
      IoEvent::UserArtistFollowCheck(artist_ids) => {
        self.user_artist_check_follow(artist_ids).await;
      }
      IoEvent::GetAlbum(album_id) => {
        self.get_album(album_id).await;
      }
      IoEvent::TransferPlaybackToDevice(device_id) => {
        self.transfert_playback_to_device(device_id).await;
      }
      IoEvent::GetAlbumForTrack(track_id) => {
        self.get_album_for_track(track_id).await;
      }
      IoEvent::Shuffle(shuffle_state) => {
        self.shuffle(shuffle_state).await;
      }
      IoEvent::CurrentUserSavedTracksContains(track_ids) => {
        self.current_user_saved_tracks_contains(track_ids).await;
      }
      IoEvent::GetCurrentUserSavedShows(offset) => {
        self.get_current_user_saved_shows(offset).await;
      }
      IoEvent::CurrentUserSavedShowsContains(show_ids) => {
        self.current_user_saved_shows_contains(show_ids).await;
      }
      IoEvent::CurrentUserSavedShowDelete(show_id) => {
        self.current_user_saved_shows_delete(show_id).await;
      }
      IoEvent::CurrentUserSavedShowAdd(show_id) => {
        self.current_user_saved_shows_add(show_id).await;
      }
      IoEvent::GetShowEpisodes(show) => {
        self.get_show_episodes(show).await;
      }
      IoEvent::GetShow(show_id) => {
        self.get_show(show_id).await;
      }
      IoEvent::GetCurrentShowEpisodes(show_id, offset) => {
        self.get_current_show_episodes(show_id, offset).await;
      }
      IoEvent::AddItemToQueue(item) => {
        self.add_item_to_queue(item).await;
      }
      IoEvent::GetLyrics {
        track_id,
        artist,
        track,
        album,
        duration_ms,
      } => {
        self
          .get_lyrics(track_id, artist, track, album, duration_ms)
          .await;
      }
    };

    let mut app = self.app.lock().await;
    app.is_loading = false;
  }

  async fn handle_error(&mut self, e: anyhow::Error) {
    let mut app = self.app.lock().await;
    app.handle_error(e);
  }

  fn record_if_rate_limited(
    &mut self,
    endpoint: ApiEndpoint,
    e: &ClientError,
  ) -> Option<Duration> {
    let retry_after = extract_rate_limit_retry_after(e, rate_limit_retry_after(e))?;
    self.record_endpoint_rate_limit(endpoint, retry_after);
    Some(retry_after)
  }

  async fn handle_spotify_error(
    &mut self,
    endpoint: ApiEndpoint,
    e: ClientError,
  ) -> Option<Duration> {
    if let Some(retry_after) = self.record_if_rate_limited(endpoint, &e) {
      return Some(retry_after);
    }
    self.handle_error(anyhow!(e)).await;
    None
  }

  async fn handle_anyhow_spotify_error(
    &mut self,
    endpoint: ApiEndpoint,
    e: anyhow::Error,
  ) -> Option<Duration> {
    if let Some(retry_after) = parse_rate_limit_from_message(&e.to_string()) {
      self.record_endpoint_rate_limit(endpoint, retry_after);
      return Some(retry_after);
    }
    self.handle_error(e).await;
    None
  }

  async fn get_user(&mut self) {
    if self.is_endpoint_rate_limited(ApiEndpoint::UserProfile) {
      return;
    }
    match self.spotify.current_user().await {
      Ok(user) => {
        let mut app = self.app.lock().await;
        app.user = Some(user);
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::UserProfile, e).await;
      }
    }
  }

  async fn get_devices(&mut self) {
    if self.is_endpoint_rate_limited(ApiEndpoint::Devices) {
      return;
    }
    match self.spotify.device().await {
      Ok(result) => {
        let mut app = self.app.lock().await;
        app.push_navigation_stack(RouteId::SelectedDevice, ActiveBlock::SelectDevice);
        if !result.devices.is_empty() {
          app.devices = Some(result);
          // Select the first device in the list
          app.selected_device_index = Some(0);
        }
      }
      Err(e) => {
        self.record_if_rate_limited(ApiEndpoint::Devices, &e);
      }
    }
  }

  async fn get_current_playback(&mut self) {
    if let Some(remaining) = self.endpoint_rate_limit_remaining(ApiEndpoint::PlaybackState) {
      let mut app = self.app.lock().await;
      let next_delay = remaining.max(app.playback_poll_interval());
      app.schedule_next_playback_poll(next_delay);
      app.is_fetching_current_playback = false;
      return;
    }

    let context = self
      .spotify
      .current_playback(
        None,
        Some(vec![AdditionalType::Episode, AdditionalType::Track]),
      )
      .await;

    match context {
      Ok(Some(c)) => {
        let is_rate_limited = self.is_library_contains_rate_limited();
        let mut app = self.app.lock().await;
        let next_poll = if c.is_playing {
          app.playback_poll_interval()
        } else {
          app.idle_playback_poll_interval()
        };
        app.current_playback_context = Some(c.clone());
        app.instant_since_last_current_playback_poll = Instant::now();
        app.schedule_next_playback_poll(next_poll);

        match c.item {
          Some(PlayingItem::Track(track)) => {
            let lyrics_key = track.id.clone().unwrap_or_else(|| track.uri.clone());
            if app.lyrics_track_id.as_deref() != Some(lyrics_key.as_str()) {
              app.lyrics_track_id = Some(lyrics_key.clone());
              app.lyrics = LyricsStatus::Loading;
              app.home_scroll = 0;
              let primary_artist = track
                .artists
                .first()
                .map(|a| a.name.clone())
                .unwrap_or_default();
              app.dispatch(IoEvent::GetLyrics {
                track_id: lyrics_key,
                artist: primary_artist,
                track: track.name.clone(),
                album: track.album.name.clone(),
                duration_ms: track.duration_ms,
              });
            }
            if let Some(track_id) = track.id {
              let (cached_liked, should_fetch) = should_fetch_playback_track_saved_status(
                &mut self.last_playback_track_id,
                &track_id,
                &self.liked_tracks_cache,
                is_rate_limited,
              );
              if let Some(is_liked) = cached_liked {
                Self::sync_liked_status_in_app(&mut app, &track_id, is_liked);
              } else if should_fetch {
                app.dispatch(IoEvent::CurrentUserSavedTracksContains(vec![track_id]));
              }
            } else {
              self.last_playback_track_id = None;
            }
          }
          Some(PlayingItem::Episode(_episode)) => {
            self.last_playback_track_id = None;
            app.lyrics_track_id = None;
            app.lyrics = LyricsStatus::Idle;
          }
          None => {
            self.last_playback_track_id = None;
          }
        }
      }
      Ok(None) => {
        self.last_playback_track_id = None;
        let mut app = self.app.lock().await;
        app.instant_since_last_current_playback_poll = Instant::now();
        let idle_delay = app.idle_playback_poll_interval();
        app.schedule_next_playback_poll(idle_delay);
      }
      Err(e) => {
        if let Some(retry_after) = self
          .handle_spotify_error(ApiEndpoint::PlaybackState, e)
          .await
        {
          let mut app = self.app.lock().await;
          let next_delay = retry_after.max(app.playback_poll_interval());
          app.schedule_next_playback_poll(next_delay);
        } else {
          let mut app = self.app.lock().await;
          let idle_delay = app.idle_playback_poll_interval();
          app.schedule_next_playback_poll(idle_delay);
        }
      }
    }

    let mut app = self.app.lock().await;
    app.seek_ms.take();
    app.is_fetching_current_playback = false;
  }

  async fn current_user_saved_tracks_contains(&mut self, ids: Vec<String>) {
    let uncached_ids = {
      let mut app = self.app.lock().await;
      self.apply_cached_tracks_and_collect_missing(&mut app, &ids)
    };

    if uncached_ids.is_empty() || self.is_library_contains_rate_limited() {
      return;
    }

    match self
      .spotify
      .current_user_saved_tracks_contains(&uncached_ids)
      .await
    {
      Ok(is_saved_vec) => {
        let mut app = self.app.lock().await;
        for (i, id) in uncached_ids.into_iter().enumerate() {
          if let Some(&is_liked) = is_saved_vec.get(i) {
            self.cache_liked_track(&mut app, id, is_liked);
          }
        }
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::LibraryContains, e)
          .await;
      }
    }
  }

  async fn get_playlist_tracks(&mut self, playlist_id: String, playlist_offset: u32) {
    if playlist_offset > 0 {
      if self.active_playlist_fetch.as_ref() != Some(&(playlist_id.clone(), playlist_offset)) {
        return;
      }
    }
    self.active_playlist_fetch = None;

    if self.is_endpoint_rate_limited(ApiEndpoint::PlaylistTracks) {
      return;
    }
    match self
      .spotify
      .user_playlist_tracks(
        "spotify",
        &playlist_id,
        None,
        Some(self.large_search_limit),
        Some(playlist_offset),
        None,
      )
      .await
    {
      Ok(playlist_tracks) => {
        let next_offset = next_page_offset(
          playlist_offset,
          playlist_tracks.limit,
          playlist_tracks.items.len(),
          playlist_tracks.total,
          playlist_tracks.next.as_deref(),
        );
        let tracks: Vec<FullTrack> = playlist_tracks
          .items
          .iter()
          .filter_map(|item| item.track.clone())
          .collect();

        if playlist_offset == 0 {
          self.set_tracks_to_table(tracks).await;

          let mut app = self.app.lock().await;
          app.track_table.selected_index = 0;
          app.playlist_offset = 0;
          app.playlist_tracks = Some(playlist_tracks);
          if app.get_current_route().id != RouteId::TrackTable {
            app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
          }
          if let Some(next) = next_offset {
            self.active_playlist_fetch = Some((playlist_id.clone(), next));
            app.dispatch(IoEvent::GetPlaylistTracks(playlist_id, next));
          }
        } else {
          let is_rate_limited = self.is_library_contains_rate_limited();
          let mut app = self.app.lock().await;
          let track_ids: Vec<String> = tracks.iter().filter_map(|item| item.id.clone()).collect();
          let uncached_ids = self.apply_cached_tracks_and_collect_missing(&mut app, &track_ids);

          if let Some(existing) = app.playlist_tracks.as_mut() {
            existing.items.extend(playlist_tracks.items);
            existing.next = playlist_tracks.next;
            existing.total = playlist_tracks.total;
          }
          if matches!(
            app.track_table.context,
            Some(TrackTableContext::MyPlaylists) | Some(TrackTableContext::PlaylistSearch)
          ) {
            app.track_table.tracks.extend(tracks);
          }
          if !uncached_ids.is_empty() && !is_rate_limited {
            app.dispatch(IoEvent::CurrentUserSavedTracksContains(uncached_ids));
          }
          if let Some(next) = next_offset {
            self.active_playlist_fetch = Some((playlist_id.clone(), next));
            app.dispatch(IoEvent::GetPlaylistTracks(playlist_id, next));
          }
        }
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::PlaylistTracks, e)
          .await;
      }
    }
  }

  async fn set_tracks_to_table(&mut self, tracks: Vec<FullTrack>) {
    let is_rate_limited = self.is_library_contains_rate_limited();
    let mut app = self.app.lock().await;
    app.track_table.tracks = tracks.clone();

    let track_ids: Vec<String> = tracks.into_iter().filter_map(|item| item.id).collect();
    let uncached_ids = self.apply_cached_tracks_and_collect_missing(&mut app, &track_ids);

    // Send this event round (don't block here)
    if !uncached_ids.is_empty() && !is_rate_limited {
      app.dispatch(IoEvent::CurrentUserSavedTracksContains(uncached_ids));
    }
  }

  async fn set_artists_to_table(&mut self, artists: Vec<FullArtist>) {
    let mut app = self.app.lock().await;
    app.artists = artists;
  }

  async fn get_made_for_you_playlist_tracks(
    &mut self,
    playlist_id: String,
    made_for_you_offset: u32,
  ) {
    if made_for_you_offset > 0 {
      if self.active_made_for_you_fetch.as_ref() != Some(&(playlist_id.clone(), made_for_you_offset))
      {
        return;
      }
    }
    self.active_made_for_you_fetch = None;

    if self.is_endpoint_rate_limited(ApiEndpoint::PlaylistTracks) {
      return;
    }
    match self
      .spotify
      .user_playlist_tracks(
        "spotify",
        &playlist_id,
        None,
        Some(self.large_search_limit),
        Some(made_for_you_offset),
        None,
      )
      .await
    {
      Ok(made_for_you_tracks) => {
        let next_offset = next_page_offset(
          made_for_you_offset,
          made_for_you_tracks.limit,
          made_for_you_tracks.items.len(),
          made_for_you_tracks.total,
          made_for_you_tracks.next.as_deref(),
        );
        let tracks: Vec<FullTrack> = made_for_you_tracks
          .items
          .iter()
          .filter_map(|item| item.track.clone())
          .collect();

        if made_for_you_offset == 0 {
          self.set_tracks_to_table(tracks).await;

          let mut app = self.app.lock().await;
          app.track_table.selected_index = 0;
          app.made_for_you_offset = 0;
          app.made_for_you_tracks = Some(made_for_you_tracks);
          if app.get_current_route().id != RouteId::TrackTable {
            app.push_navigation_stack(RouteId::TrackTable, ActiveBlock::TrackTable);
          }
          if let Some(next) = next_offset {
            self.active_made_for_you_fetch = Some((playlist_id.clone(), next));
            app.dispatch(IoEvent::GetMadeForYouPlaylistTracks(playlist_id, next));
          }
        } else {
          let is_rate_limited = self.is_library_contains_rate_limited();
          let mut app = self.app.lock().await;
          let track_ids: Vec<String> = tracks.iter().filter_map(|item| item.id.clone()).collect();
          let uncached_ids = self.apply_cached_tracks_and_collect_missing(&mut app, &track_ids);

          if let Some(existing) = app.made_for_you_tracks.as_mut() {
            existing.items.extend(made_for_you_tracks.items);
            existing.next = made_for_you_tracks.next;
            existing.total = made_for_you_tracks.total;
          }
          if app.track_table.context == Some(TrackTableContext::MadeForYou) {
            app.track_table.tracks.extend(tracks);
          }
          if !uncached_ids.is_empty() && !is_rate_limited {
            app.dispatch(IoEvent::CurrentUserSavedTracksContains(uncached_ids));
          }
          if let Some(next) = next_offset {
            self.active_made_for_you_fetch = Some((playlist_id.clone(), next));
            app.dispatch(IoEvent::GetMadeForYouPlaylistTracks(playlist_id, next));
          }
        }
      }
      Err(e) => {
        self.record_if_rate_limited(ApiEndpoint::PlaylistTracks, &e);
      }
    }
  }

  async fn get_current_user_saved_shows(&mut self, offset: Option<u32>) {
    let req_offset = offset.unwrap_or(0);
    if offset.is_some() && self.expected_saved_shows_offset != offset {
      return;
    }
    self.expected_saved_shows_offset = None;

    if self.is_endpoint_rate_limited(ApiEndpoint::SavedShows) {
      return;
    }
    match self
      .spotify
      .get_saved_show(self.large_search_limit, offset)
      .await
    {
      Ok(saved_shows) => {
        let next_offset = next_page_offset(
          req_offset,
          saved_shows.limit,
          saved_shows.items.len(),
          saved_shows.total,
          saved_shows.next.as_deref(),
        );
        let mut app = self.app.lock().await;
        for item in &saved_shows.items {
          self.cache_saved_show(&mut app, item.show.id.clone(), true);
        }
        if offset.is_none() {
          app.library.saved_shows = ScrollableResultPages::new();
          app.shows_list_index = 0;
          app.library.saved_shows.add_pages(saved_shows);
        } else if let Some(existing) = app.library.saved_shows.get_mut_results(Some(0)) {
          existing.items.extend(saved_shows.items);
          existing.next = saved_shows.next;
          existing.total = saved_shows.total;
        } else {
          app.library.saved_shows.add_pages(saved_shows);
        }
        if let Some(next) = next_offset {
          self.expected_saved_shows_offset = Some(next);
          app.dispatch(IoEvent::GetCurrentUserSavedShows(Some(next)));
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::SavedShows, e).await;
      }
    }
  }

  async fn current_user_saved_shows_contains(&mut self, show_ids: Vec<String>) {
    let uncached_ids = {
      let mut app = self.app.lock().await;
      self.apply_cached_shows_and_collect_missing(&mut app, &show_ids)
    };

    if uncached_ids.is_empty() || self.is_library_contains_rate_limited() {
      return;
    }
    match self
      .spotify
      .check_users_saved_shows(uncached_ids.to_owned())
      .await
    {
      Ok(are_followed) => {
        let mut app = self.app.lock().await;
        for (i, id) in uncached_ids.into_iter().enumerate() {
          if let Some(&is_followed) = are_followed.get(i) {
            self.cache_saved_show(&mut app, id, is_followed);
          }
        }
      }
      Err(e) => {
        self.record_if_rate_limited(ApiEndpoint::LibraryContains, &e);
      }
    }
  }

  async fn get_show_episodes(&mut self, show: Box<SimplifiedShow>) {
    self.active_show_episodes_fetch = None;
    if self.is_endpoint_rate_limited(ApiEndpoint::Show) {
      return;
    }
    let show_id = show.id.clone();
    match self
      .spotify
      .get_shows_episodes(show_id.clone(), self.large_search_limit, 0, None)
      .await
    {
      Ok(episodes) => {
        if !episodes.items.is_empty() {
          let next_offset = next_page_offset(
            0,
            episodes.limit,
            episodes.items.len(),
            episodes.total,
            episodes.next.as_deref(),
          );
          let mut app = self.app.lock().await;
          app.library.show_episodes = ScrollableResultPages::new();
          app.episode_list_index = 0;
          app.library.show_episodes.add_pages(episodes);

          app.selected_show_simplified = Some(SelectedShow { show: *show });

          app.episode_table_context = EpisodeTableContext::Simplified;

          app.push_navigation_stack(RouteId::PodcastEpisodes, ActiveBlock::EpisodeTable);
          if let Some(next) = next_offset {
            self.active_show_episodes_fetch = Some((show_id.clone(), next));
            app.dispatch(IoEvent::GetCurrentShowEpisodes(show_id, Some(next)));
          }
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::Show, e).await;
      }
    }
  }

  async fn get_show(&mut self, show_id: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::Show) {
      return;
    }
    match self.spotify.get_a_show(show_id, None).await {
      Ok(show) => {
        let selected_show = SelectedFullShow { show };

        let mut app = self.app.lock().await;

        app.selected_show_full = Some(selected_show);

        app.episode_table_context = EpisodeTableContext::Full;
        app.push_navigation_stack(RouteId::PodcastEpisodes, ActiveBlock::EpisodeTable);
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::Show, e).await;
      }
    }
  }

  async fn get_current_show_episodes(&mut self, show_id: String, offset: Option<u32>) {
    let req_offset = offset.unwrap_or(0);
    if offset.is_some()
      && self.active_show_episodes_fetch.as_ref() != Some(&(show_id.clone(), req_offset))
    {
      return;
    }
    self.active_show_episodes_fetch = None;

    if self.is_endpoint_rate_limited(ApiEndpoint::Show) {
      return;
    }
    match self
      .spotify
      .get_shows_episodes(show_id.clone(), self.large_search_limit, offset, None)
      .await
    {
      Ok(episodes) => {
        let next_offset = next_page_offset(
          req_offset,
          episodes.limit,
          episodes.items.len(),
          episodes.total,
          episodes.next.as_deref(),
        );
        let mut app = self.app.lock().await;
        if offset.is_none() {
          app.library.show_episodes = ScrollableResultPages::new();
          app.episode_list_index = 0;
          app.library.show_episodes.add_pages(episodes);
        } else if let Some(existing) = app.library.show_episodes.get_mut_results(Some(0)) {
          existing.items.extend(episodes.items);
          existing.next = episodes.next;
          existing.total = episodes.total;
        } else {
          app.library.show_episodes.add_pages(episodes);
        }
        if let Some(next) = next_offset {
          self.active_show_episodes_fetch = Some((show_id.clone(), next));
          app.dispatch(IoEvent::GetCurrentShowEpisodes(show_id, Some(next)));
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::Show, e).await;
      }
    }
  }

  async fn get_search_results(&mut self, search_term: String, country: Option<Country>) {
    if self.is_endpoint_rate_limited(ApiEndpoint::Search) {
      return;
    }
    let limit = self.small_search_limit.max(1).min(10);

    let search_track = self.spotify.search(
      &search_term,
      SearchType::Track,
      limit,
      0,
      country,
      None,
    );

    let search_artist = self.spotify.search(
      &search_term,
      SearchType::Artist,
      limit,
      0,
      country,
      None,
    );

    let search_album = self.spotify.search(
      &search_term,
      SearchType::Album,
      limit,
      0,
      country,
      None,
    );

    let search_playlist = self.spotify.search(
      &search_term,
      SearchType::Playlist,
      limit,
      0,
      country,
      None,
    );

    let search_show = self.spotify.search(
      &search_term,
      SearchType::Show,
      limit,
      0,
      country,
      None,
    );

    // Run the futures concurrently; don't let one failing category discard results from the others
    let (track_res, artist_res, album_res, playlist_res, show_res) = tokio::join!(
      search_track,
      search_artist,
      search_album,
      search_playlist,
      search_show
    );

    let mut first_err: Option<anyhow::Error> = None;

    let track_results = match track_res {
      Ok(SearchResult::Tracks(r)) => Some(r),
      Err(e) => {
        if self.record_if_rate_limited(ApiEndpoint::Search, &e).is_none() {
          first_err.get_or_insert_with(|| anyhow!(e));
        }
        None
      }
      _ => None,
    };
    let artist_results = match artist_res {
      Ok(SearchResult::Artists(r)) => Some(r),
      Err(e) => {
        if self.record_if_rate_limited(ApiEndpoint::Search, &e).is_none() {
          first_err.get_or_insert_with(|| anyhow!(e));
        }
        None
      }
      _ => None,
    };
    let album_results = match album_res {
      Ok(SearchResult::Albums(r)) => Some(r),
      Err(e) => {
        if self.record_if_rate_limited(ApiEndpoint::Search, &e).is_none() {
          first_err.get_or_insert_with(|| anyhow!(e));
        }
        None
      }
      _ => None,
    };
    let playlist_results = match playlist_res {
      Ok(SearchResult::Playlists(r)) => Some(r),
      Err(e) => {
        if self.record_if_rate_limited(ApiEndpoint::Search, &e).is_none() {
          first_err.get_or_insert_with(|| anyhow!(e));
        }
        None
      }
      _ => None,
    };
    let show_results = match show_res {
      Ok(SearchResult::Shows(r)) => Some(r),
      Err(e) => {
        if self.record_if_rate_limited(ApiEndpoint::Search, &e).is_none() {
          first_err.get_or_insert_with(|| anyhow!(e));
        }
        None
      }
      _ => None,
    };

    if track_results.is_none()
      && artist_results.is_none()
      && album_results.is_none()
      && playlist_results.is_none()
      && show_results.is_none()
    {
      if let Some(err) = first_err {
        self
          .handle_anyhow_spotify_error(ApiEndpoint::Search, err)
          .await;
      }
      return;
    }

    let is_library_contains_rate_limited = self.is_library_contains_rate_limited();
    let mut app = self.app.lock().await;

    if let Some(ref artists) = artist_results {
      let artist_ids: Vec<String> = artists
        .items
        .iter()
        .map(|item| item.id.to_owned())
        .collect();
      let uncached_ids = self.apply_cached_artists_and_collect_missing(&mut app, &artist_ids);
      if !uncached_ids.is_empty() && !is_library_contains_rate_limited {
        app.dispatch(IoEvent::UserArtistFollowCheck(uncached_ids));
      }
    }

    if let Some(ref albums) = album_results {
      let album_ids: Vec<String> = albums
        .items
        .iter()
        .filter_map(|album| album.id.to_owned())
        .collect();
      let uncached_ids = self.apply_cached_albums_and_collect_missing(&mut app, &album_ids);
      if !uncached_ids.is_empty() && !is_library_contains_rate_limited {
        app.dispatch(IoEvent::CurrentUserSavedAlbumsContains(uncached_ids));
      }
    }

    if let Some(ref shows) = show_results {
      let show_ids: Vec<String> = shows.items.iter().map(|show| show.id.to_owned()).collect();
      let uncached_ids = self.apply_cached_shows_and_collect_missing(&mut app, &show_ids);
      if !uncached_ids.is_empty() && !is_library_contains_rate_limited {
        app.dispatch(IoEvent::CurrentUserSavedShowsContains(uncached_ids));
      }
    }

    app.search_results.tracks = track_results;
    app.search_results.artists = artist_results;
    app.search_results.albums = album_results;
    app.search_results.playlists = playlist_results;
    app.search_results.shows = show_results;
  }

  async fn get_current_user_saved_tracks(&mut self, offset: Option<u32>) {
    let req_offset = offset.unwrap_or(0);
    if offset.is_some() && self.expected_saved_tracks_offset != offset {
      return;
    }
    self.expected_saved_tracks_offset = None;

    if self.is_endpoint_rate_limited(ApiEndpoint::SavedTracks) {
      return;
    }
    match self
      .spotify
      .current_user_saved_tracks(self.large_search_limit, offset)
      .await
    {
      Ok(saved_tracks) => {
        let next_offset = next_page_offset(
          req_offset,
          saved_tracks.limit,
          saved_tracks.items.len(),
          saved_tracks.total,
          saved_tracks.next.as_deref(),
        );
        let new_tracks: Vec<FullTrack> = saved_tracks
          .items
          .iter()
          .map(|item| item.track.clone())
          .collect();

        let mut app = self.app.lock().await;
        for item in &saved_tracks.items {
          if let Some(track_id) = &item.track.id {
            self.cache_liked_track(&mut app, track_id.to_string(), true);
          }
        }

        if offset.is_none() {
          app.track_table.tracks = new_tracks;
          app.track_table.selected_index = 0;
          app.library.saved_tracks = ScrollableResultPages::new();
          app.library.saved_tracks.add_pages(saved_tracks);
          app.track_table.context = Some(TrackTableContext::SavedTracks);
        } else {
          if let Some(existing) = app.library.saved_tracks.get_mut_results(Some(0)) {
            existing.items.extend(saved_tracks.items);
            existing.next = saved_tracks.next;
            existing.total = saved_tracks.total;
          } else {
            app.library.saved_tracks.add_pages(saved_tracks);
          }
          if app.track_table.context == Some(TrackTableContext::SavedTracks) {
            app.track_table.tracks.extend(new_tracks);
          }
        }

        if let Some(next) = next_offset {
          self.expected_saved_tracks_offset = Some(next);
          app.dispatch(IoEvent::GetCurrentSavedTracks(Some(next)));
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::SavedTracks, e).await;
      }
    }
  }

  async fn start_playback(
    &mut self,
    context_uri: Option<String>,
    uris: Option<Vec<String>>,
    offset: Option<usize>,
  ) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      return;
    }

    let fallback_uris = if context_uri.is_some() {
      uris.clone()
    } else {
      None
    };

    let raw_offset = offset;
    let (uris, context_uri, effective_offset) = if context_uri.is_some() {
      (None, context_uri, offset)
    } else if let Some(uri_list) = uris {
      let (windowed, rel_idx) =
        slice_playback_uris(uri_list, offset.unwrap_or(0), MAX_PLAYBACK_URIS);
      (Some(windowed), None, Some(rel_idx))
    } else {
      (None, None, offset)
    };

    let offset = effective_offset.and_then(|o| for_position(o as u32));

    let device_id = self.client_config.device_id.clone();
    let result = match device_id {
      Some(device_id) => {
        match self
          .spotify
          .start_playback(
            Some(device_id.to_string()),
            context_uri.clone(),
            uris.clone(),
            offset.clone(),
            None,
          )
          .await
        {
          Ok(()) => Ok(()),
          Err(e) => {
            if self
              .record_if_rate_limited(ApiEndpoint::PlaybackControl, &e)
              .is_some()
            {
              return;
            }
            let err_str = e.to_string();
            let is_restriction = err_str.contains("Restriction violated") || err_str.contains("403");
            if is_restriction && context_uri.is_some() {
              if let Some(fb_uris) = fallback_uris.filter(|v| !v.is_empty()) {
                let fb_idx = {
                  let app = self.app.lock().await;
                  match raw_offset {
                    Some(o) if o < fb_uris.len() => o,
                    _ => app
                      .track_table
                      .selected_index
                      .min(fb_uris.len().saturating_sub(1)),
                  }
                };
                let (windowed_uris, rel_idx) =
                  slice_playback_uris(fb_uris, fb_idx, MAX_PLAYBACK_URIS);
                match self
                  .spotify
                  .start_playback(
                    Some(device_id.to_string()),
                    None,
                    Some(windowed_uris),
                    for_position(rel_idx as u32),
                    None,
                  )
                  .await
                {
                  Ok(()) => Ok(()),
                  Err(e2) => {
                    if self
                      .record_if_rate_limited(ApiEndpoint::PlaybackControl, &e2)
                      .is_some()
                    {
                      return;
                    }
                    Err(anyhow!(e2))
                  }
                }
              } else {
                Err(anyhow!(e))
              }
            } else if is_restriction && context_uri.is_none() && uris.is_none() {
              // Resume fallback when the active device lost its context
              let current_track = {
                let app = self.app.lock().await;
                app.current_playback_context.as_ref().and_then(|ctx| {
                  let pos = ctx.progress_ms;
                  match ctx.item.as_ref() {
                    Some(PlayingItem::Track(t)) => Some((t.uri.clone(), pos)),
                    Some(PlayingItem::Episode(ep)) => Some((ep.uri.clone(), pos)),
                    None => None,
                  }
                })
              };
              if let Some((track_uri, pos_ms)) = current_track {
                match self
                  .spotify
                  .start_playback(
                    Some(device_id.to_string()),
                    None,
                    Some(vec![track_uri]),
                    None,
                    pos_ms,
                  )
                  .await
                {
                  Ok(()) => Ok(()),
                  Err(e2) => {
                    if self
                      .record_if_rate_limited(ApiEndpoint::PlaybackControl, &e2)
                      .is_some()
                    {
                      return;
                    }
                    Err(anyhow!(e2))
                  }
                }
              } else {
                Err(anyhow!(e))
              }
            } else {
              Err(anyhow!(e))
            }
          }
        }
      }
      None => Err(anyhow!("No device_id selected")),
    };

    match result {
      Ok(()) => {
        let mut app = self.app.lock().await;
        app.song_progress_ms = 0;
        app.is_fetching_current_playback = true;
        app.dispatch(IoEvent::GetCurrentPlayback);
      }
      Err(e) => {
        self
          .handle_anyhow_spotify_error(ApiEndpoint::PlaybackControl, e)
          .await;
      }
    }
  }

  async fn seek(&mut self, position_ms: u32) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      let mut app = self.app.lock().await;
      app.seek_ms.take();
      app.is_fetching_current_playback = false;
      let poll = app.playback_poll_interval();
      app.schedule_next_playback_poll(poll);
      return;
    }

    if let Some(device_id) = &self.client_config.device_id {
      match self
        .spotify
        .seek_track(position_ms, Some(device_id.to_string()))
        .await
      {
        Ok(()) => {
          // Wait between seek and status query.
          // Without it, the Spotify API may return the old progress.
          tokio::time::delay_for(Duration::from_millis(1000)).await;
          self.get_current_playback().await;
        }
        Err(e) => {
          let retry_after = self
            .handle_spotify_error(ApiEndpoint::PlaybackControl, e)
            .await;
          let mut app = self.app.lock().await;
          app.seek_ms.take();
          app.is_fetching_current_playback = false;
          let delay = retry_after
            .map(|d| d.max(app.playback_poll_interval()))
            .unwrap_or_else(|| app.playback_poll_interval());
          app.schedule_next_playback_poll(delay);
        }
      };
    } else {
      let mut app = self.app.lock().await;
      app.seek_ms.take();
      app.is_fetching_current_playback = false;
      let poll = app.playback_poll_interval();
      app.schedule_next_playback_poll(poll);
    }
  }

  async fn next_track(&mut self) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      let mut app = self.app.lock().await;
      app.seek_ms.take();
      app.is_fetching_current_playback = false;
      let poll = app.playback_poll_interval();
      app.schedule_next_playback_poll(poll);
      return;
    }
    match self
      .spotify
      .next_track(self.client_config.device_id.clone())
      .await
    {
      Ok(()) => {
        self.get_current_playback().await;
      }
      Err(e) => {
        let retry_after = self
          .handle_spotify_error(ApiEndpoint::PlaybackControl, e)
          .await;
        let mut app = self.app.lock().await;
        app.seek_ms.take();
        app.is_fetching_current_playback = false;
        let delay = retry_after
          .map(|d| d.max(app.playback_poll_interval()))
          .unwrap_or_else(|| app.playback_poll_interval());
        app.schedule_next_playback_poll(delay);
      }
    };
  }

  async fn previous_track(&mut self) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      return;
    }
    match self
      .spotify
      .previous_track(self.client_config.device_id.clone())
      .await
    {
      Ok(()) => {
        self.get_current_playback().await;
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::PlaybackControl, e)
          .await;
      }
    };
  }

  async fn shuffle(&mut self, shuffle_state: bool) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      return;
    }
    match self
      .spotify
      .shuffle(!shuffle_state, self.client_config.device_id.clone())
      .await
    {
      Ok(()) => {
        // Update the UI eagerly (otherwise the UI will wait until the next polling interval)
        let mut app = self.app.lock().await;
        if let Some(current_playback_context) = &mut app.current_playback_context {
          current_playback_context.shuffle_state = !shuffle_state;
        };
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::PlaybackControl, e)
          .await;
      }
    };
  }

  async fn repeat(&mut self, repeat_state: RepeatState) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      return;
    }
    let next_repeat_state = match repeat_state {
      RepeatState::Off => RepeatState::Context,
      RepeatState::Context => RepeatState::Track,
      RepeatState::Track => RepeatState::Off,
    };
    match self
      .spotify
      .repeat(next_repeat_state, self.client_config.device_id.clone())
      .await
    {
      Ok(()) => {
        let mut app = self.app.lock().await;
        if let Some(current_playback_context) = &mut app.current_playback_context {
          current_playback_context.repeat_state = next_repeat_state;
        };
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::PlaybackControl, e)
          .await;
      }
    };
  }

  async fn pause_playback(&mut self) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      return;
    }
    match self
      .spotify
      .pause_playback(self.client_config.device_id.clone())
      .await
    {
      Ok(()) => {
        self.get_current_playback().await;
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::PlaybackControl, e)
          .await;
      }
    };
  }

  async fn change_volume(&mut self, volume_percent: u8) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      return;
    }
    match self
      .spotify
      .volume(volume_percent, self.client_config.device_id.clone())
      .await
    {
      Ok(()) => {
        let mut app = self.app.lock().await;
        if let Some(current_playback_context) = &mut app.current_playback_context {
          current_playback_context.device.volume_percent = volume_percent.into();
        };
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::PlaybackControl, e)
          .await;
      }
    };
  }

  async fn get_artist(
    &mut self,
    artist_id: String,
    input_artist_name: String,
    country: Option<Country>,
  ) {
    if self.is_endpoint_rate_limited(ApiEndpoint::Artist) {
      return;
    }
    let artist_name = if input_artist_name.is_empty() {
      match self.spotify.artist(&artist_id).await {
        Ok(full_artist) => full_artist.name,
        Err(e) => {
          if self
            .record_if_rate_limited(ApiEndpoint::Artist, &e)
            .is_some()
          {
            return;
          }
          String::new()
        }
      }
    } else {
      input_artist_name
    };
    let albums = self.spotify.artist_albums(
      &artist_id,
      None,
      country,
      Some(self.large_search_limit),
      Some(0),
    );
    let top_tracks = self.spotify.artist_top_tracks(&artist_id, country);
    let related_artist = self.spotify.artist_related_artists(&artist_id);

    match try_join!(albums, top_tracks, related_artist) {
      Ok((albums, top_tracks, related_artist)) => {
        let is_library_contains_rate_limited = self.is_library_contains_rate_limited();
        let mut app = self.app.lock().await;

        let album_ids: Vec<String> = albums
          .items
          .iter()
          .filter_map(|item| item.id.to_owned())
          .collect();
        let uncached_album_ids =
          self.apply_cached_albums_and_collect_missing(&mut app, &album_ids);
        if !uncached_album_ids.is_empty() && !is_library_contains_rate_limited {
          app.dispatch(IoEvent::CurrentUserSavedAlbumsContains(uncached_album_ids));
        }

        app.artist = Some(Artist {
          artist_name,
          albums,
          related_artists: related_artist.artists,
          top_tracks: top_tracks.tracks,
          selected_album_index: 0,
          selected_related_artist_index: 0,
          selected_top_track_index: 0,
          artist_hovered_block: ArtistBlock::TopTracks,
          artist_selected_block: ArtistBlock::Empty,
        });
      }
      Err(e) => {
        self.record_if_rate_limited(ApiEndpoint::Artist, &e);
      }
    }
  }

  async fn get_album_tracks(&mut self, album: Box<SimplifiedAlbum>) {
    self.active_album_tracks_fetch = None;
    if self.is_endpoint_rate_limited(ApiEndpoint::Album) {
      return;
    }
    if let Some(album_id) = album.id.clone() {
      match self
        .spotify
        .album_track(&album_id, self.large_search_limit, 0)
        .await
      {
        Ok(tracks) => {
          let next_offset = next_page_offset(
            0,
            tracks.limit,
            tracks.items.len(),
            tracks.total,
            tracks.next.as_deref(),
          );
          let track_ids = tracks
            .items
            .iter()
            .filter_map(|item| item.id.clone())
            .collect::<Vec<String>>();

          let is_rate_limited = self.is_library_contains_rate_limited();
          let mut app = self.app.lock().await;
          app.selected_album_simplified = Some(SelectedAlbum {
            album: *album,
            tracks,
            selected_index: 0,
          });

          app.album_table_context = AlbumTableContext::Simplified;
          app.push_navigation_stack(RouteId::AlbumTracks, ActiveBlock::AlbumTracks);
          let uncached_ids = self.apply_cached_tracks_and_collect_missing(&mut app, &track_ids);
          if !uncached_ids.is_empty() && !is_rate_limited {
            app.dispatch(IoEvent::CurrentUserSavedTracksContains(uncached_ids));
          }
          if let Some(next) = next_offset {
            self.active_album_tracks_fetch = Some((album_id.clone(), next));
            app.dispatch(IoEvent::GetAlbumTracksPage(album_id, next));
          }
        }
        Err(e) => {
          self.handle_spotify_error(ApiEndpoint::Album, e).await;
        }
      }
    }
  }

  async fn get_album_tracks_page(&mut self, album_id: String, offset: u32) {
    if self.active_album_tracks_fetch.as_ref() != Some(&(album_id.clone(), offset)) {
      return;
    }
    self.active_album_tracks_fetch = None;

    if self.is_endpoint_rate_limited(ApiEndpoint::Album) {
      return;
    }
    match self
      .spotify
      .album_track(&album_id, self.large_search_limit, offset)
      .await
    {
      Ok(tracks) => {
        let next_offset = next_page_offset(
          offset,
          tracks.limit,
          tracks.items.len(),
          tracks.total,
          tracks.next.as_deref(),
        );
        let track_ids = tracks
          .items
          .iter()
          .filter_map(|item| item.id.clone())
          .collect::<Vec<String>>();

        let is_rate_limited = self.is_library_contains_rate_limited();
        let mut app = self.app.lock().await;
        match app.album_table_context {
          AlbumTableContext::Simplified => {
            if let Some(selected) = app.selected_album_simplified.as_mut() {
              if selected.album.id.as_deref() == Some(album_id.as_str()) {
                selected.tracks.items.extend(tracks.items);
                selected.tracks.next = tracks.next;
                selected.tracks.total = tracks.total;
              }
            }
          }
          AlbumTableContext::Full => {
            if let Some(selected) = app.selected_album_full.as_mut() {
              if selected.album.id == album_id {
                selected.album.tracks.items.extend(tracks.items);
                selected.album.tracks.next = tracks.next;
                selected.album.tracks.total = tracks.total;
              }
            }
          }
        }
        let uncached_ids = self.apply_cached_tracks_and_collect_missing(&mut app, &track_ids);
        if !uncached_ids.is_empty() && !is_rate_limited {
          app.dispatch(IoEvent::CurrentUserSavedTracksContains(uncached_ids));
        }
        if let Some(next) = next_offset {
          self.active_album_tracks_fetch = Some((album_id.clone(), next));
          app.dispatch(IoEvent::GetAlbumTracksPage(album_id, next));
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::Album, e).await;
      }
    }
  }

  async fn get_recommendations_for_seed(
    &mut self,
    seed_artists: Option<Vec<String>>,
    seed_tracks: Option<Vec<String>>,
    first_track: Box<Option<FullTrack>>,
    country: Option<Country>,
  ) {
    if self.is_endpoint_rate_limited(ApiEndpoint::Recommendations) {
      return;
    }
    let empty_payload: Map<String, Value> = Map::new();

    match self
      .spotify
      .recommendations(
        seed_artists,            // artists
        None,                    // genres
        seed_tracks,             // tracks
        self.large_search_limit, // adjust playlist to screen size
        country,                 // country
        &empty_payload,          // payload
      )
      .await
    {
      Ok(result) => {
        if let Some(mut recommended_tracks) = self.extract_recommended_tracks(&result).await {
          //custom first track
          if let Some(track) = *first_track {
            recommended_tracks.insert(0, track);
          }

          let track_ids = recommended_tracks
            .iter()
            .map(|x| x.uri.clone())
            .collect::<Vec<String>>();

          self.set_tracks_to_table(recommended_tracks.clone()).await;

          let mut app = self.app.lock().await;
          app.recommended_tracks = recommended_tracks;
          app.track_table.context = Some(TrackTableContext::RecommendedTracks);

          if app.get_current_route().id != RouteId::Recommendations {
            app.push_navigation_stack(RouteId::Recommendations, ActiveBlock::TrackTable);
          };

          app.dispatch(IoEvent::StartPlayback(None, Some(track_ids), Some(0)));
        }
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::Recommendations, e)
          .await;
      }
    }
  }

  async fn extract_recommended_tracks(
    &mut self,
    recommendations: &Recommendations,
  ) -> Option<Vec<FullTrack>> {
    if self.is_endpoint_rate_limited(ApiEndpoint::Track) {
      return None;
    }
    let tracks = recommendations
      .clone()
      .tracks
      .into_iter()
      .map(|item| item.uri)
      .collect::<Vec<String>>();
    match self
      .spotify
      .tracks(tracks.iter().map(|x| &x[..]).collect::<Vec<&str>>(), None)
      .await
    {
      Ok(result) => Some(result.tracks),
      Err(e) => {
        self.record_if_rate_limited(ApiEndpoint::Track, &e);
        None
      }
    }
  }

  async fn get_recommendations_for_track_id(&mut self, id: String, country: Option<Country>) {
    if self.is_endpoint_rate_limited(ApiEndpoint::Track) {
      return;
    }
    match self.spotify.track(&id).await {
      Ok(track) => {
        let track_id_list = track.id.as_ref().map(|id| vec![id.to_string()]);
        self
          .get_recommendations_for_seed(None, track_id_list, Box::new(Some(track)), country)
          .await;
      }
      Err(e) => {
        self.record_if_rate_limited(ApiEndpoint::Track, &e);
      }
    }
  }

  async fn toggle_save_track(&mut self, track_id: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::LibraryModify) {
      return;
    }
    let is_currently_saved = match self.liked_tracks_cache.get(&track_id).copied() {
      Some(is_saved) => is_saved,
      None => {
        if self.is_library_contains_rate_limited() {
          return;
        }
        match self
          .spotify
          .current_user_saved_tracks_contains(&[track_id.clone()])
          .await
        {
          Ok(saved) => {
            let is_saved = saved.first() == Some(&true);
            self.liked_tracks_cache.insert(track_id.clone(), is_saved);
            is_saved
          }
          Err(e) => {
            self
              .handle_spotify_error(ApiEndpoint::LibraryContains, e)
              .await;
            return;
          }
        }
      }
    };

    if is_currently_saved {
      match self
        .spotify
        .current_user_saved_tracks_delete(&[track_id.clone()])
        .await
      {
        Ok(()) => {
          let mut app = self.app.lock().await;
          self.cache_liked_track(&mut app, track_id, false);
        }
        Err(e) => {
          self
            .handle_spotify_error(ApiEndpoint::LibraryModify, e)
            .await;
        }
      }
    } else {
      match self
        .spotify
        .current_user_saved_tracks_add(&[track_id.clone()])
        .await
      {
        Ok(()) => {
          let mut app = self.app.lock().await;
          self.cache_liked_track(&mut app, track_id, true);
        }
        Err(e) => {
          self
            .handle_spotify_error(ApiEndpoint::LibraryModify, e)
            .await;
        }
      }
    }
  }

  async fn get_followed_artists(&mut self, after: Option<String>) {
    if after.is_some() && self.expected_followed_artists_after != after {
      return;
    }
    self.expected_followed_artists_after = None;

    if self.is_endpoint_rate_limited(ApiEndpoint::FollowedArtists) {
      return;
    }
    let current_after = after.clone();
    match self
      .spotify
      .current_user_followed_artists(self.large_search_limit, after)
      .await
    {
      Ok(saved_artists) => {
        let next_cursor = next_artist_cursor(
          current_after.as_deref(),
          saved_artists.artists.next.as_deref(),
          saved_artists.artists.cursors.after.as_deref(),
          saved_artists.artists.items.last().map(|a| a.id.as_str()),
          saved_artists.artists.items.len(),
        );
        let mut app = self.app.lock().await;
        for artist in &saved_artists.artists.items {
          self.cache_followed_artist(&mut app, artist.id.clone(), true);
        }
        if current_after.is_none() {
          app.artists = saved_artists.artists.items.to_owned();
          app.artists_list_index = 0;
          app.library.saved_artists = ScrollableResultPages::new();
          app.library.saved_artists.add_pages(saved_artists.artists);
        } else {
          app.artists.extend(saved_artists.artists.items.clone());
          if let Some(existing) = app.library.saved_artists.get_mut_results(Some(0)) {
            existing.items.extend(saved_artists.artists.items);
            existing.next = saved_artists.artists.next;
            existing.cursors = saved_artists.artists.cursors;
            existing.total = saved_artists.artists.total;
          } else {
            app.library.saved_artists.add_pages(saved_artists.artists);
          }
        }
        if let Some(cursor) = next_cursor {
          self.expected_followed_artists_after = Some(cursor.clone());
          app.dispatch(IoEvent::GetFollowedArtists(Some(cursor)));
        }
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::FollowedArtists, e)
          .await;
      }
    };
  }

  async fn user_artist_check_follow(&mut self, artist_ids: Vec<String>) {
    let uncached_ids = {
      let mut app = self.app.lock().await;
      self.apply_cached_artists_and_collect_missing(&mut app, &artist_ids)
    };
    if uncached_ids.is_empty() || self.is_library_contains_rate_limited() {
      return;
    }
    match self.spotify.user_artist_check_follow(&uncached_ids).await {
      Ok(are_followed) => {
        let mut app = self.app.lock().await;
        for (i, id) in uncached_ids.into_iter().enumerate() {
          if let Some(&is_followed) = are_followed.get(i) {
            self.cache_followed_artist(&mut app, id, is_followed);
          }
        }
      }
      Err(e) => {
        self.record_if_rate_limited(ApiEndpoint::LibraryContains, &e);
      }
    }
  }

  async fn get_current_user_saved_albums(&mut self, offset: Option<u32>) {
    let req_offset = offset.unwrap_or(0);
    if offset.is_some() && self.expected_saved_albums_offset != offset {
      return;
    }
    self.expected_saved_albums_offset = None;

    if self.is_endpoint_rate_limited(ApiEndpoint::SavedAlbums) {
      return;
    }
    match self
      .spotify
      .current_user_saved_albums(self.large_search_limit, offset)
      .await
    {
      Ok(saved_albums) => {
        let next_offset = next_page_offset(
          req_offset,
          saved_albums.limit,
          saved_albums.items.len(),
          saved_albums.total,
          saved_albums.next.as_deref(),
        );
        let mut app = self.app.lock().await;
        for item in &saved_albums.items {
          self.cache_saved_album(&mut app, item.album.id.clone(), true);
        }
        if offset.is_none() {
          app.library.saved_albums = ScrollableResultPages::new();
          app.album_list_index = 0;
          app.library.saved_albums.add_pages(saved_albums);
        } else if let Some(existing) = app.library.saved_albums.get_mut_results(Some(0)) {
          existing.items.extend(saved_albums.items);
          existing.next = saved_albums.next;
          existing.total = saved_albums.total;
        } else {
          app.library.saved_albums.add_pages(saved_albums);
        }
        if let Some(next) = next_offset {
          self.expected_saved_albums_offset = Some(next);
          app.dispatch(IoEvent::GetCurrentUserSavedAlbums(Some(next)));
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::SavedAlbums, e).await;
      }
    };
  }

  async fn current_user_saved_albums_contains(&mut self, album_ids: Vec<String>) {
    let uncached_ids = {
      let mut app = self.app.lock().await;
      self.apply_cached_albums_and_collect_missing(&mut app, &album_ids)
    };
    if uncached_ids.is_empty() || self.is_library_contains_rate_limited() {
      return;
    }
    match self
      .spotify
      .current_user_saved_albums_contains(&uncached_ids)
      .await
    {
      Ok(are_followed) => {
        let mut app = self.app.lock().await;
        for (i, id) in uncached_ids.into_iter().enumerate() {
          if let Some(&is_followed) = are_followed.get(i) {
            self.cache_saved_album(&mut app, id, is_followed);
          }
        }
      }
      Err(e) => {
        self.record_if_rate_limited(ApiEndpoint::LibraryContains, &e);
      }
    }
  }

  pub async fn current_user_saved_album_delete(&mut self, album_id: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::LibraryModify) {
      return;
    }
    match self
      .spotify
      .current_user_saved_albums_delete(&[album_id.to_owned()])
      .await
    {
      Ok(_) => {
        self.get_current_user_saved_albums(None).await;
        let mut app = self.app.lock().await;
        self.cache_saved_album(&mut app, album_id, false);
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::LibraryModify, e)
          .await;
      }
    };
  }

  async fn current_user_saved_album_add(&mut self, album_id: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::LibraryModify) {
      return;
    }
    match self
      .spotify
      .current_user_saved_albums_add(&[album_id.to_owned()])
      .await
    {
      Ok(_) => {
        let mut app = self.app.lock().await;
        self.cache_saved_album(&mut app, album_id, true);
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::LibraryModify, e)
          .await;
      }
    }
  }

  async fn current_user_saved_shows_delete(&mut self, show_id: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::LibraryModify) {
      return;
    }
    match self
      .spotify
      .remove_users_saved_shows(vec![show_id.to_owned()], None)
      .await
    {
      Ok(_) => {
        self.get_current_user_saved_shows(None).await;
        let mut app = self.app.lock().await;
        self.cache_saved_show(&mut app, show_id, false);
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::LibraryModify, e)
          .await;
      }
    }
  }

  async fn current_user_saved_shows_add(&mut self, show_id: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::LibraryModify) {
      return;
    }
    match self.spotify.save_shows(vec![show_id.to_owned()]).await {
      Ok(_) => {
        self.get_current_user_saved_shows(None).await;
        let mut app = self.app.lock().await;
        self.cache_saved_show(&mut app, show_id, true);
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::LibraryModify, e)
          .await;
      }
    }
  }

  async fn user_unfollow_artists(&mut self, artist_ids: Vec<String>) {
    if self.is_endpoint_rate_limited(ApiEndpoint::LibraryModify) {
      return;
    }
    match self.spotify.user_unfollow_artists(&artist_ids).await {
      Ok(_) => {
        self.get_followed_artists(None).await;
        let mut app = self.app.lock().await;
        for id in artist_ids {
          self.cache_followed_artist(&mut app, id, false);
        }
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::LibraryModify, e)
          .await;
      }
    }
  }

  async fn user_follow_artists(&mut self, artist_ids: Vec<String>) {
    if self.is_endpoint_rate_limited(ApiEndpoint::LibraryModify) {
      return;
    }
    match self.spotify.user_follow_artists(&artist_ids).await {
      Ok(_) => {
        self.get_followed_artists(None).await;
        let mut app = self.app.lock().await;
        for id in artist_ids {
          self.cache_followed_artist(&mut app, id, true);
        }
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::LibraryModify, e)
          .await;
      }
    }
  }

  async fn user_follow_playlist(
    &mut self,
    playlist_owner_id: String,
    playlist_id: String,
    is_public: Option<bool>,
  ) {
    if self.is_endpoint_rate_limited(ApiEndpoint::LibraryModify) {
      return;
    }
    match self
      .spotify
      .user_playlist_follow_playlist(&playlist_owner_id, &playlist_id, is_public)
      .await
    {
      Ok(_) => {
        self.get_current_user_playlists().await;
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::LibraryModify, e)
          .await;
      }
    }
  }

  async fn user_unfollow_playlist(&mut self, user_id: String, playlist_id: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::LibraryModify) {
      return;
    }
    match self
      .spotify
      .user_playlist_unfollow(&user_id, &playlist_id)
      .await
    {
      Ok(_) => {
        self.get_current_user_playlists().await;
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::LibraryModify, e)
          .await;
      }
    }
  }

  async fn made_for_you_search_and_add(&mut self, search_string: String, country: Option<Country>) {
    if self.is_endpoint_rate_limited(ApiEndpoint::Search) {
      return;
    }
    const SPOTIFY_ID: &str = "spotify";
    let limit = self.large_search_limit.max(1).min(10);

    match self
      .spotify
      .search(
        &search_string,
        SearchType::Playlist,
        limit,
        0,
        country,
        None,
      )
      .await
    {
      Ok(SearchResult::Playlists(mut search_playlists)) => {
        let mut filtered_playlists = search_playlists
          .items
          .iter()
          .filter(|playlist| playlist.owner.id == SPOTIFY_ID && playlist.name == search_string)
          .map(|playlist| playlist.to_owned())
          .collect::<Vec<SimplifiedPlaylist>>();

        let mut app = self.app.lock().await;
        if !app.library.made_for_you_playlists.pages.is_empty() {
          app
            .library
            .made_for_you_playlists
            .get_mut_results(None)
            .unwrap()
            .items
            .append(&mut filtered_playlists);
        } else {
          search_playlists.items = filtered_playlists;
          app
            .library
            .made_for_you_playlists
            .add_pages(search_playlists);
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::Search, e).await;
      }
      _ => {}
    }
  }

  async fn get_audio_analysis(&mut self, uri: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::AudioAnalysis) {
      return;
    }
    match self.spotify.audio_analysis(&uri).await {
      Ok(result) => {
        let mut app = self.app.lock().await;
        app.audio_analysis = Some(result);
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::AudioAnalysis, e)
          .await;
      }
    }
  }

  async fn get_current_user_playlists(&mut self) {
    self.expected_playlists_offset = None;
    if self.is_endpoint_rate_limited(ApiEndpoint::Playlists) {
      return;
    }
    let playlists = self
      .spotify
      .current_user_playlists(self.large_search_limit, None)
      .await;

    match playlists {
      Ok(p) => {
        let next_offset = next_page_offset(
          0,
          p.limit,
          p.items.len(),
          p.total,
          p.next.as_deref(),
        );
        let mut app = self.app.lock().await;
        let has_items = !p.items.is_empty();
        app.playlists = Some(p);
        // Select the first playlist
        app.selected_playlist_index = if has_items { Some(0) } else { None };
        if let Some(next) = next_offset {
          self.expected_playlists_offset = Some(next);
          app.dispatch(IoEvent::GetPlaylistsPage(next));
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::Playlists, e).await;
      }
    };
  }

  async fn get_current_user_playlists_page(&mut self, offset: u32) {
    if self.expected_playlists_offset != Some(offset) {
      return;
    }
    self.expected_playlists_offset = None;

    if self.is_endpoint_rate_limited(ApiEndpoint::Playlists) {
      return;
    }
    match self
      .spotify
      .current_user_playlists(self.large_search_limit, Some(offset))
      .await
    {
      Ok(p) => {
        let next_offset = next_page_offset(
          offset,
          p.limit,
          p.items.len(),
          p.total,
          p.next.as_deref(),
        );
        let mut app = self.app.lock().await;
        let has_items = if let Some(existing) = app.playlists.as_mut() {
          existing.items.extend(p.items);
          existing.next = p.next;
          existing.total = p.total;
          !existing.items.is_empty()
        } else {
          let has_items = !p.items.is_empty();
          app.playlists = Some(p);
          has_items
        };
        if app.selected_playlist_index.is_none() && has_items {
          app.selected_playlist_index = Some(0);
        }
        if let Some(next) = next_offset {
          self.expected_playlists_offset = Some(next);
          app.dispatch(IoEvent::GetPlaylistsPage(next));
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::Playlists, e).await;
      }
    }
  }

  async fn get_recently_played(&mut self) {
    if self.is_endpoint_rate_limited(ApiEndpoint::RecentlyPlayed) {
      return;
    }
    match self
      .spotify
      .current_user_recently_played(self.large_search_limit)
      .await
    {
      Ok(result) => {
        let track_ids = result
          .items
          .iter()
          .filter_map(|item| item.track.id.clone())
          .collect::<Vec<String>>();

        self.current_user_saved_tracks_contains(track_ids).await;

        let mut app = self.app.lock().await;

        app.recently_played.result = Some(result.clone());
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::RecentlyPlayed, e)
          .await;
      }
    }
  }

  async fn get_album(&mut self, album_id: String) {
    self.active_album_tracks_fetch = None;
    if self.is_endpoint_rate_limited(ApiEndpoint::Album) {
      return;
    }
    match self.spotify.album(&album_id).await {
      Ok(album) => {
        let next_offset = next_page_offset(
          0,
          album.tracks.limit,
          album.tracks.items.len(),
          album.tracks.total,
          album.tracks.next.as_deref(),
        );
        let id = album.id.clone();
        let selected_album = SelectedFullAlbum {
          album,
          selected_index: 0,
        };

        let mut app = self.app.lock().await;

        app.selected_album_full = Some(selected_album);
        app.saved_album_tracks_index = 0;
        app.album_table_context = AlbumTableContext::Full;
        app.push_navigation_stack(RouteId::AlbumTracks, ActiveBlock::AlbumTracks);
        if let Some(next) = next_offset {
          self.active_album_tracks_fetch = Some((id.clone(), next));
          app.dispatch(IoEvent::GetAlbumTracksPage(id, next));
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::Album, e).await;
      }
    }
  }

  async fn get_album_for_track(&mut self, track_id: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::Track)
      || self.is_endpoint_rate_limited(ApiEndpoint::Album)
    {
      return;
    }
    match self.spotify.track(&track_id).await {
      Ok(track) => {
        // It is unclear when the id can ever be None, but perhaps a track can be album-less. If
        // so, there isn't much to do here anyways, since we're looking for the parent album.
        let album_id = match track.album.id {
          Some(id) => id,
          None => return,
        };

        match self.spotify.album(&album_id).await {
          Ok(album) => {
            // The way we map to the UI is zero-indexed, but Spotify is 1-indexed.
            let zero_indexed_track_number = track.track_number - 1;
            let selected_album = SelectedFullAlbum {
              album,
              // Overflow should be essentially impossible here, so we prefer the cleaner 'as'.
              selected_index: zero_indexed_track_number as usize,
            };

            let mut app = self.app.lock().await;

            app.selected_album_full = Some(selected_album.clone());
            app.saved_album_tracks_index = selected_album.selected_index;
            app.album_table_context = AlbumTableContext::Full;
            app.push_navigation_stack(RouteId::AlbumTracks, ActiveBlock::AlbumTracks);
          }
          Err(e) => {
            self.record_if_rate_limited(ApiEndpoint::Album, &e);
          }
        }
      }
      Err(e) => {
        self.handle_spotify_error(ApiEndpoint::Track, e).await;
      }
    }
  }

  async fn transfert_playback_to_device(&mut self, device_id: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      return;
    }
    match self.spotify.transfer_playback(&device_id, true).await {
      Ok(()) => {
        self.get_current_playback().await;
      }
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::PlaybackControl, e)
          .await;
        return;
      }
    };

    match self.client_config.set_device_id(device_id) {
      Ok(()) => {
        let mut app = self.app.lock().await;
        app.pop_navigation_stack();
      }
      Err(e) => {
        self.handle_error(e).await;
      }
    };
  }

  async fn refresh_authentication(&mut self) {
    if let Some(new_token_info) = self.oauth.get_cached_token().await {
      let (new_spotify, new_token_expiry) = get_spotify(new_token_info);
      self.spotify = new_spotify;
      let mut app = self.app.lock().await;
      app.spotify_token_expiry = new_token_expiry;
      app.next_auth_refresh_at = Instant::now();
      app.is_refreshing_authentication = false;
    } else {
      let mut app = self.app.lock().await;
      app.schedule_next_auth_refresh(Duration::from_secs(AUTH_REFRESH_RETRY_BACKOFF_SECS));
      app.is_refreshing_authentication = false;
    }
  }

  async fn add_item_to_queue(&mut self, item: String) {
    if self.is_endpoint_rate_limited(ApiEndpoint::PlaybackControl) {
      return;
    }
    match self
      .spotify
      .add_item_to_queue(item, self.client_config.device_id.clone())
      .await
    {
      Ok(()) => (),
      Err(e) => {
        self
          .handle_spotify_error(ApiEndpoint::PlaybackControl, e)
          .await;
      }
    }
  }

  async fn get_lyrics(
    &mut self,
    track_id: String,
    artist: String,
    track: String,
    album: String,
    duration_ms: u32,
  ) {
    let status = fetch_lyrics(&artist, &track, &album, duration_ms).await;
    let mut app = self.app.lock().await;
    if app.lyrics_track_id.as_deref() == Some(track_id.as_str()) {
      app.lyrics = status;
    }
  }
}

#[cfg(test)]
mod tests {
  use rspotify::model::{
    page::Page,
    playlist::{FullPlaylist, PlaylistTrack, SimplifiedPlaylist},
  };

  #[test]
  fn deserialize_me_playlists_with_items_field() {
    let payload = r#"{
      "href": "https://api.spotify.com/v1/me/playlists?offset=0&limit=17",
      "limit": 17,
      "next": null,
      "offset": 0,
      "previous": null,
      "total": 1,
      "items": [
        {
          "collaborative": false,
          "external_urls": {"spotify": "https://open.spotify.com/playlist/pl123"},
          "href": "https://api.spotify.com/v1/playlists/pl123",
          "id": "pl123",
          "images": null,
          "name": "Mi Playlist",
          "owner": {
            "display_name": "Sergi",
            "external_urls": {"spotify": "https://open.spotify.com/user/sergi"},
            "href": "https://api.spotify.com/v1/users/sergi",
            "id": "sergi",
            "type": "user",
            "uri": "spotify:user:sergi"
          },
          "public": true,
          "snapshot_id": "snap1",
          "items": {
            "href": "https://api.spotify.com/v1/playlists/pl123/items",
            "total": 22
          },
          "type": "playlist",
          "uri": "spotify:playlist:pl123"
        }
      ]
    }"#;

    let page: Page<SimplifiedPlaylist> = serde_json::from_str(payload).unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].tracks.get("total").unwrap().as_u64(), Some(22));
    assert_eq!(
      page.items[0].tracks.get("href").unwrap().as_str(),
      Some("https://api.spotify.com/v1/playlists/pl123/items")
    );
  }

  #[test]
  fn deserialize_playlist_items_and_full_playlist_with_new_schema() {
    let payload = r#"{
      "collaborative": false,
      "description": null,
      "external_urls": {"spotify": "https://open.spotify.com/playlist/pl123"},
      "followers": null,
      "href": "https://api.spotify.com/v1/playlists/pl123",
      "id": "pl123",
      "images": [],
      "name": "Mi Playlist",
      "owner": {
        "display_name": "Sergi",
        "external_urls": {"spotify": "https://open.spotify.com/user/sergi"},
        "href": "https://api.spotify.com/v1/users/sergi",
        "id": "sergi",
        "type": "user",
        "uri": "spotify:user:sergi"
      },
      "public": true,
      "snapshot_id": "snap1",
      "items": {
        "href": "https://api.spotify.com/v1/playlists/pl123/items",
        "limit": 20,
        "next": null,
        "offset": 0,
        "previous": null,
        "total": 1,
        "items": [
          {
            "added_at": "2026-03-01T12:00:00Z",
            "added_by": null,
            "is_local": false,
            "item": {
              "album": {
                "album_type": "album",
                "artists": [],
                "external_urls": {},
                "href": "https://api.spotify.com/v1/albums/alb1",
                "id": "alb1",
                "images": [],
                "name": "Album 1",
                "type": "album",
                "uri": "spotify:album:alb1"
              },
              "artists": [],
              "disc_number": 1,
              "duration_ms": 180000,
              "explicit": false,
              "external_urls": {},
              "href": "https://api.spotify.com/v1/tracks/trk1",
              "id": "trk1",
              "is_local": false,
              "name": "Track 1",
              "preview_url": null,
              "track_number": 1,
              "type": "track",
              "uri": "spotify:track:trk1"
            }
          }
        ]
      },
      "type": "playlist",
      "uri": "spotify:playlist:pl123"
    }"#;

    let playlist: FullPlaylist = serde_json::from_str(payload).unwrap();
    assert_eq!(playlist.tracks.total, 1);
    let first: &PlaylistTrack = &playlist.tracks.items[0];
    assert_eq!(first.track.as_ref().unwrap().name, "Track 1");
  }

  #[test]
  fn deserialize_search_results_with_null_items_and_missing_dev_mode_fields() {
    use rspotify::model::search::SearchResult;

    let playlists_payload = r#"{
      "playlists": {
        "href": "https://api.spotify.com/v1/search?query=Daily+Drive&type=playlist&offset=0&limit=10",
        "limit": 10,
        "next": null,
        "offset": 0,
        "previous": null,
        "total": 2,
        "items": [
          null,
          {
            "collaborative": false,
            "external_urls": {"spotify": "https://open.spotify.com/playlist/pl1"},
            "href": "https://api.spotify.com/v1/playlists/pl1",
            "id": "pl1",
            "images": null,
            "name": "Daily Drive",
            "owner": {
              "display_name": "Spotify",
              "external_urls": {},
              "href": "https://api.spotify.com/v1/users/spotify",
              "id": "spotify",
              "type": "user",
              "uri": "spotify:user:spotify"
            },
            "public": true,
            "snapshot_id": "snap1",
            "items": {"href": "https://api.spotify.com/v1/playlists/pl1/items", "total": 10},
            "type": "playlist",
            "uri": "spotify:playlist:pl1"
          }
        ]
      }
    }"#;

    match serde_json::from_str::<SearchResult>(playlists_payload).unwrap() {
      SearchResult::Playlists(page) => {
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].name, "Daily Drive");
      }
      _ => panic!("expected playlists search result"),
    }

    let shows_payload = r#"{
      "shows": {
        "href": "https://api.spotify.com/v1/search?query=test&type=show&offset=0&limit=10",
        "limit": 10,
        "next": null,
        "offset": 0,
        "previous": null,
        "total": 1,
        "items": [
          null,
          {
            "explicit": false,
            "href": "https://api.spotify.com/v1/shows/sh1",
            "id": "sh1",
            "images": null,
            "name": "Test Podcast",
            "type": "show",
            "uri": "spotify:show:sh1"
          }
        ]
      }
    }"#;

    match serde_json::from_str::<SearchResult>(shows_payload).unwrap() {
      SearchResult::Shows(page) => {
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].name, "Test Podcast");
      }
      _ => panic!("expected shows search result"),
    }
  }

  #[test]
  fn partition_cached_track_ids_filters_and_deduplicates() {
    use super::partition_cached_track_ids;
    use std::collections::HashMap;

    let mut cache = HashMap::new();
    cache.insert("t1".to_string(), true);
    cache.insert("t2".to_string(), false);

    let ids = vec![
      "t1".to_string(),
      "t3".to_string(),
      "t2".to_string(),
      "t3".to_string(),
      "t4".to_string(),
    ];

    let (cached, uncached) = partition_cached_track_ids(&ids, &cache);
    assert_eq!(
      cached,
      vec![("t1".to_string(), true), ("t2".to_string(), false)]
    );
    assert_eq!(uncached, vec!["t3".to_string(), "t4".to_string()]);
  }

  #[test]
  fn rate_limit_retry_after_parsing_and_backoff_window() {
    use super::{
      extract_rate_limit_retry_after, is_rate_limited_at, parse_rate_limit_from_message,
      DEFAULT_RATE_LIMIT_RETRY_SECS,
    };
    use std::time::{Duration, Instant};

    assert_eq!(
      parse_rate_limit_from_message(
        "Exceeded API request limit - please wait 45 seconds [GET https://api.spotify.com/v1/me/library/contains?uris=spotify%3Atrack%3A1]"
      ),
      Some(Duration::from_secs(45))
    );
    assert_eq!(
      parse_rate_limit_from_message(
        "Exceeded API request limit - please wait 0 seconds [GET https://api.spotify.com/v1/me/library/contains]"
      ),
      Some(Duration::from_secs(1))
    );
    assert_eq!(
      parse_rate_limit_from_message(
        "Exceeded API request limit [GET https://api.spotify.com/v1/me/library/contains]"
      ),
      Some(Duration::from_secs(DEFAULT_RATE_LIMIT_RETRY_SECS))
    );
    assert_eq!(
      parse_rate_limit_from_message("Spotify API error code 403: Forbidden"),
      None
    );

    assert_eq!(
      extract_rate_limit_retry_after(&"any error", Some(Some(12))),
      Some(Duration::from_secs(12))
    );
    assert_eq!(
      extract_rate_limit_retry_after(&"any error", Some(Some(0))),
      Some(Duration::from_secs(1))
    );
    assert_eq!(
      extract_rate_limit_retry_after(&"any error", Some(None)),
      Some(Duration::from_secs(DEFAULT_RATE_LIMIT_RETRY_SECS))
    );

    let now = Instant::now();
    assert!(!is_rate_limited_at(None, now));
    assert!(is_rate_limited_at(Some(now + Duration::from_secs(10)), now));
    assert!(!is_rate_limited_at(Some(now), now));
  }

  #[test]
  fn playback_polling_respects_next_poll_deadline_and_in_flight_flag() {
    use crate::app::App;
    use crate::network::IoEvent;
    use crate::user_config::UserConfig;
    use std::sync::mpsc;
    use std::time::{Duration, Instant, SystemTime};

    let (tx, rx) = mpsc::channel();
    let mut app = App::new(tx, UserConfig::new(), SystemTime::now());

    // Scheduled in the future -> tick should not dispatch
    app.schedule_next_playback_poll(Duration::from_secs(10));
    app.update_on_tick();
    assert!(rx.try_recv().is_err());
    assert!(!app.is_fetching_current_playback);

    // Once deadline is reached -> dispatches once and sets in-flight flag
    app.next_playback_poll_at = Instant::now() - Duration::from_millis(1);
    app.update_on_tick();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::GetCurrentPlayback)));
    assert!(app.is_fetching_current_playback);

    // Subsequent ticks while in-flight must not dispatch again
    app.update_on_tick();
    assert!(rx.try_recv().is_err());
  }

  #[test]
  fn playback_track_saved_check_only_fires_on_track_change_and_uses_cache() {
    use super::should_fetch_playback_track_saved_status;
    use std::collections::HashMap;

    let mut last_track: Option<String> = None;
    let mut cache: HashMap<String, bool> = HashMap::new();

    // First time seeing track t1 (uncached): triggers library/contains once
    assert_eq!(
      should_fetch_playback_track_saved_status(&mut last_track, "t1", &cache, false),
      (None, true)
    );
    // Subsequent polling cycles on same track t1: NEVER re-triggers even if not yet cached
    assert_eq!(
      should_fetch_playback_track_saved_status(&mut last_track, "t1", &cache, false),
      (None, false)
    );

    // Track changes to t2 while cached: uses cache directly, 0 API requests
    cache.insert("t2".to_string(), true);
    assert_eq!(
      should_fetch_playback_track_saved_status(&mut last_track, "t2", &cache, false),
      (Some(true), false)
    );

    // Track changes to t3 while rate-limited: skipped
    assert_eq!(
      should_fetch_playback_track_saved_status(&mut last_track, "t3", &cache, true),
      (None, false)
    );
  }

  #[test]
  fn auth_refresh_in_main_loop_respects_in_flight_and_backoff() {
    use crate::app::App;
    use crate::network::IoEvent;
    use crate::user_config::UserConfig;
    use std::sync::mpsc;
    use std::time::{Duration, SystemTime};

    let (tx, rx) = mpsc::channel();
    let expired = SystemTime::now() - Duration::from_secs(60);
    let mut app = App::new(tx, UserConfig::new(), expired);

    // First check dispatches RefreshAuthentication once and marks in-flight
    app.refresh_authentication_if_needed();
    assert!(matches!(rx.try_recv(), Ok(IoEvent::RefreshAuthentication)));
    assert!(app.is_refreshing_authentication);

    // Subsequent loop iterations while in-flight must not dispatch again
    app.refresh_authentication_if_needed();
    assert!(rx.try_recv().is_err());

    // After failure with backoff scheduled, must not dispatch until backoff expires
    app.is_refreshing_authentication = false;
    app.schedule_next_auth_refresh(Duration::from_secs(30));
    app.refresh_authentication_if_needed();
    assert!(rx.try_recv().is_err());
  }

  #[tokio::test]
  async fn http_429_pauses_only_affected_endpoint_without_blocking_error_modal() {
    use super::{ApiEndpoint, Network};
    use crate::app::{ActiveBlock, App};
    use crate::config::ClientConfig;
    use crate::user_config::UserConfig;
    use rspotify::client::{rate_limited_error, Spotify};
    use rspotify::oauth2::SpotifyOAuth;
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, SystemTime};
    use tokio::sync::Mutex;

    let (tx, _rx) = mpsc::channel();
    let app = Arc::new(Mutex::new(App::new(tx, UserConfig::new(), SystemTime::now())));
    let oauth = SpotifyOAuth::default();
    let spotify = Spotify::default().access_token("test-token").build();
    let mut network = Network::new(oauth, spotify, ClientConfig::new(), &app);

    let err = rate_limited_error(Some(12), "GET https://api.spotify.com/v1/me/player");

    let retry = network
      .handle_spotify_error(ApiEndpoint::PlaybackState, err)
      .await;
    assert_eq!(retry, Some(Duration::from_secs(12)));
    assert!(network.is_endpoint_rate_limited(ApiEndpoint::PlaybackState));
    assert!(!network.is_endpoint_rate_limited(ApiEndpoint::Playlists));

    // Must NOT show blocking error modal or set api_error
    let app_guard = app.lock().await;
    assert_ne!(app_guard.get_current_route().active_block, ActiveBlock::Error);
    assert!(app_guard.api_error.is_empty());
  }

  #[test]
  fn playback_context_deserializes_negative_progress_ms_as_zero() {
    use rspotify::model::context::CurrentlyPlaybackContext;

    let playback_json = |progress_field: &str| {
      format!(
        r#"{{
          "device": {{
            "id": "43b6a5fe6f06c9e337c940b105643b3cde68c943",
            "is_active": true,
            "is_private_session": false,
            "is_restricted": false,
            "name": "TerminalPC",
            "supports_volume": true,
            "type": "Computer",
            "volume_percent": 48
          }},
          "shuffle_state": false,
          "smart_shuffle": false,
          "repeat_state": "off",
          "is_playing": true,
          "timestamp": 1797158244700,
          "context": null,
          {}
          "item": null,
          "currently_playing_type": "track",
          "actions": {{ "disallows": {{}} }}
        }}"#,
        progress_field
      )
    };

    let neg: CurrentlyPlaybackContext =
      serde_json::from_str(&playback_json(r#""progress_ms": -134,"#)).unwrap();
    assert_eq!(neg.progress_ms, Some(0));

    let pos: CurrentlyPlaybackContext =
      serde_json::from_str(&playback_json(r#""progress_ms": 12345,"#)).unwrap();
    assert_eq!(pos.progress_ms, Some(12345));

    let null_val: CurrentlyPlaybackContext =
      serde_json::from_str(&playback_json(r#""progress_ms": null,"#)).unwrap();
    assert_eq!(null_val.progress_ms, None);

    let missing: CurrentlyPlaybackContext =
      serde_json::from_str(&playback_json("")).unwrap();
    assert_eq!(missing.progress_ms, None);
  }

  #[test]
  fn pagination_helpers_advance_safely_without_loops() {
    use super::{next_artist_cursor, next_page_offset, parse_offset_from_next_url};

    assert_eq!(
      parse_offset_from_next_url("https://api.spotify.com/v1/me/tracks?offset=50&limit=50"),
      Some(50)
    );
    assert_eq!(
      parse_offset_from_next_url("https://api.spotify.com/v1/me/tracks?limit=50&offset=150"),
      Some(150)
    );
    assert_eq!(parse_offset_from_next_url("https://api.spotify.com/v1/me/tracks"), None);

    // Normal progression using next URL offset
    assert_eq!(
      next_page_offset(
        0,
        50,
        50,
        120,
        Some("https://api.spotify.com/v1/me/tracks?offset=50&limit=50")
      ),
      Some(50)
    );
    // Progression when null items were filtered out (items_len < limit)
    assert_eq!(
      next_page_offset(
        50,
        50,
        48,
        120,
        Some("https://api.spotify.com/v1/me/tracks?offset=100&limit=50")
      ),
      Some(100)
    );
    // Stops when next is None or candidate >= total or offset does not advance
    assert_eq!(next_page_offset(100, 50, 20, 120, None), None);
    assert_eq!(
      next_page_offset(
        100,
        50,
        20,
        120,
        Some("https://api.spotify.com/v1/me/tracks?offset=120&limit=50")
      ),
      None
    );
    assert_eq!(
      next_page_offset(
        50,
        50,
        50,
        120,
        Some("https://api.spotify.com/v1/me/tracks?offset=50&limit=50")
      ),
      None
    );

    // Cursor-based artist pagination
    assert_eq!(
      next_artist_cursor(
        None,
        Some("https://api.spotify.com/v1/me/following?after=a50"),
        Some("a50"),
        Some("a50"),
        50
      ),
      Some("a50".to_string())
    );
    assert_eq!(
      next_artist_cursor(
        Some("a50"),
        Some("https://api.spotify.com/v1/me/following?after=a50"),
        Some("a50"),
        Some("a50"),
        50
      ),
      None
    );
    assert_eq!(next_artist_cursor(None, None, Some("a50"), Some("a50"), 50), None);
  }

  #[test]
  fn slice_playback_uris_windows_large_lists_around_selected_track() {
    use super::slice_playback_uris;

    let uris: Vec<String> = (0..250).map(|i| format!("spotify:track:{}", i)).collect();

    // Small list fits completely
    let (small, idx) = slice_playback_uris(uris[..30].to_vec(), 12, 100);
    assert_eq!(small.len(), 30);
    assert_eq!(idx, 12);
    assert_eq!(small[idx], "spotify:track:12");

    // Track in the middle of a 250-track list
    let (mid, mid_idx) = slice_playback_uris(uris.clone(), 150, 100);
    assert_eq!(mid.len(), 100);
    assert_eq!(mid[mid_idx], "spotify:track:150");
    assert_eq!(mid[0], "spotify:track:130");

    // Track near the end of the list
    let (end, end_idx) = slice_playback_uris(uris.clone(), 245, 100);
    assert_eq!(end.len(), 100);
    assert_eq!(end[end_idx], "spotify:track:245");
    assert_eq!(end[0], "spotify:track:150");
    assert_eq!(end[99], "spotify:track:249");
  }
}
