//! All objects related to context
use std::collections::HashMap;

use super::deserialize_opt_u32_clamped;
use super::device::Device;
use super::track::FullTrack;
use super::PlayingItem;
use crate::senum::{CurrentlyPlayingType, DisallowKey, RepeatState, Type};
/// Context object
///[get the users currently playing track](https://developer.spotify.com/web-api/get-the-users-currently-playing-track/)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Context {
    pub uri: String,
    pub href: String,
    pub external_urls: HashMap<String, String>,
    #[serde(rename = "type")]
    pub _type: Type,
}

/// Full playing context
///[get information about the users current playback](https://developer.spotify.com/web-api/get-information-about-the-users-current-playback/)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FullPlayingContext {
    pub device: Device,
    pub repeat_state: RepeatState,
    pub shuffle_state: bool,
    pub context: Option<Context>,
    pub timestamp: u64,
    #[serde(default, deserialize_with = "deserialize_opt_u32_clamped")]
    pub progress_ms: Option<u32>,
    pub is_playing: bool,
    pub item: Option<FullTrack>,
}

///[get the users currently playing track](https://developer.spotify.com/web-api/get-the-users-currently-playing-track/)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SimplifiedPlayingContext {
    pub context: Option<Context>,
    pub timestamp: u64,
    #[serde(default, deserialize_with = "deserialize_opt_u32_clamped")]
    pub progress_ms: Option<u32>,
    pub is_playing: bool,
    pub item: Option<FullTrack>,
}

/// [Currently playing object](https://developer.spotify.com/documentation/web-api/reference/player/get-the-users-currently-playing-track/)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CurrentlyPlayingContext {
    pub context: Option<Context>,
    pub timestamp: u64,
    #[serde(default, deserialize_with = "deserialize_opt_u32_clamped")]
    pub progress_ms: Option<u32>,
    pub is_playing: bool,
    pub item: Option<PlayingItem>,
    pub currently_playing_type: CurrentlyPlayingType,
    pub actions: Actions,
}
/// [Currently Playback Context](https://developer.spotify.com/documentation/web-api/reference/player/get-information-about-the-users-current-playback/)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CurrentlyPlaybackContext {
    pub device: Device,
    pub repeat_state: RepeatState,
    pub shuffle_state: bool,
    pub context: Option<Context>,
    pub timestamp: u64,
    #[serde(default, deserialize_with = "deserialize_opt_u32_clamped")]
    pub progress_ms: Option<u32>,
    pub is_playing: bool,
    pub item: Option<PlayingItem>,
    pub currently_playing_type: CurrentlyPlayingType,
    pub actions: Actions,
}

/// [actions](https://developer.spotify.com/documentation/web-api/reference/player/get-the-users-currently-playing-track/)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Actions {
    pub disallows: HashMap<DisallowKey, bool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playback_json(progress_field: &str) -> String {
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
    }

    #[test]
    fn negative_progress_ms_clamps_to_zero() {
        let ctx: CurrentlyPlaybackContext =
            serde_json::from_str(&playback_json(r#""progress_ms": -134,"#)).unwrap();
        assert_eq!(ctx.progress_ms, Some(0));
    }

    #[test]
    fn positive_null_and_missing_progress_ms() {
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
}
