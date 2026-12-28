//! All kinds of playlists objects
use chrono::prelude::*;
use serde_json::Value;
use std::collections::HashMap;

use super::deserialize_null_default;
use super::image::Image;
use super::page::Page;
use super::track::FullTrack;
use super::user::PublicUser;
use crate::senum::Type;

///[playlist object simplified](https://developer.spotify.com/web-api/object-model/#playlist-object-simplified)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SimplifiedPlaylist {
    #[serde(default)]
    pub collaborative: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub external_urls: HashMap<String, String>,
    pub href: String,
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub images: Vec<Image>,
    pub name: String,
    pub owner: PublicUser,
    pub public: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub snapshot_id: String,
    #[serde(
        alias = "items",
        default,
        deserialize_with = "deserialize_null_default"
    )]
    pub tracks: HashMap<String, Value>,
    #[serde(rename = "type")]
    pub _type: Type,
    pub uri: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FullPlaylist {
    pub collaborative: bool,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub description: String,
    pub external_urls: HashMap<String, String>,
    pub followers: Option<HashMap<String, Value>>,
    pub href: String,
    pub id: String,
    #[serde(default, deserialize_with = "deserialize_null_default")]
    pub images: Vec<Image>,
    pub name: String,
    pub owner: PublicUser,
    pub public: Option<bool>,
    pub snapshot_id: String,
    #[serde(alias = "items")]
    pub tracks: Page<PlaylistTrack>,
    #[serde(rename = "type")]
    pub _type: Type,
    pub uri: String,
}

///[playlist track object](https://developer.spotify.com/web-api/object-model/#playlist-track-object)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlaylistTrack {
    pub added_at: DateTime<Utc>,
    pub added_by: Option<PublicUser>,
    #[serde(default)]
    pub is_local: bool,
    #[serde(alias = "item")]
    pub track: Option<FullTrack>,
}
///[get list featured playlists](https://developer.spotify.com/web-api/get-list-featured-playlists/)
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FeaturedPlaylists {
    pub message: String,
    pub playlists: Page<SimplifiedPlaylist>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserialize_simplified_playlist_with_items_field() {
        let json = r#"{
            "href": "https://api.spotify.com/v1/me/playlists?offset=0&limit=17",
            "limit": 17,
            "next": null,
            "offset": 0,
            "previous": null,
            "total": 1,
            "items": [
                {
                    "collaborative": false,
                    "external_urls": {"spotify": "https://open.spotify.com/playlist/abc123"},
                    "href": "https://api.spotify.com/v1/playlists/abc123",
                    "id": "abc123",
                    "images": null,
                    "name": "My Playlist",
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
                        "href": "https://api.spotify.com/v1/playlists/abc123/items",
                        "total": 22
                    },
                    "type": "playlist",
                    "uri": "spotify:playlist:abc123"
                }
            ]
        }"#;

        let page: Page<SimplifiedPlaylist> = serde_json::from_str(json).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].tracks.get("total").unwrap().as_u64(), Some(22));
        assert_eq!(
            page.items[0].tracks.get("href").unwrap().as_str(),
            Some("https://api.spotify.com/v1/playlists/abc123/items")
        );
        assert!(page.items[0].images.is_empty());
    }

    #[test]
    fn deserialize_full_playlist_and_playlist_track_with_items_and_item_fields() {
        let json = r#"{
            "collaborative": false,
            "description": null,
            "external_urls": {"spotify": "https://open.spotify.com/playlist/abc123"},
            "followers": null,
            "href": "https://api.spotify.com/v1/playlists/abc123",
            "id": "abc123",
            "images": [],
            "name": "My Playlist",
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
                "href": "https://api.spotify.com/v1/playlists/abc123/items",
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
            "uri": "spotify:playlist:abc123"
        }"#;

        let playlist: FullPlaylist = serde_json::from_str(json).unwrap();
        assert_eq!(playlist.tracks.total, 1);
        assert_eq!(playlist.tracks.items.len(), 1);
        let track = playlist.tracks.items[0].track.as_ref().unwrap();
        assert_eq!(track.name, "Track 1");
    }
}
