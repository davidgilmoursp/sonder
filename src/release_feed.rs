//! Spotify's own "What's New" feed: the releases the bell in its apps lists,
//! from every artist the listener follows, newest first. One private request
//! through the playback session, so it is cheap to ask often and shows a
//! release when Spotify publishes it.
use crate::model::{Album, ArtistRef, Provider};
use anyhow::Result;
use serde_json::{Value, json};

const HASH: &str = "d889c8c936ab192af8ced595427f5ba2acdf63478fdc0a181c8d477f8322630e";
/// The page size Spotify's own player asks for.
const LIMIT: u32 = 50;

/// Albums, singles and EPs from the feed that came out on or after `cutoff`
/// (`YYYY-MM-DD`), newest first, at most `limit`. Empty when the account
/// follows no one with news.
pub(crate) async fn load(
    session: &librespot::core::session::Session,
    cutoff: &str,
    limit: usize,
) -> Result<Vec<Album>> {
    let body = crate::artist_listeners::query(
        session,
        "queryWhatsNewFeed",
        HASH,
        json!({"offset": 0, "limit": LIMIT, "onlyUnPlayedItems": false}),
    )
    .await?;
    Ok(releases_in(&body, cutoff, limit))
}

fn releases_in(body: &Value, cutoff: &str, limit: usize) -> Vec<Album> {
    let mut albums: Vec<Album> = body
        .pointer("/data/whatsNewFeedItems/items")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(album_in).collect())
        .unwrap_or_default();
    albums.retain(|album| {
        album
            .release_date
            .as_deref()
            .is_some_and(|date| date >= cutoff)
    });
    albums.sort_by(|a, b| {
        b.release_date
            .cmp(&a.release_date)
            .then_with(|| a.name.cmp(&b.name))
    });
    albums.dedup_by(|a, b| a.source_id == b.source_id);
    albums.truncate(limit);
    albums
}

/// One feed entry. Episodes and anything else that is not an album are left out.
fn album_in(item: &Value) -> Option<Album> {
    let data = item.pointer("/content/data")?;
    let uri = data.get("uri")?.as_str()?;
    let source_id = uri.strip_prefix("spotify:album:")?.to_owned();
    let name = data.get("name")?.as_str()?;
    let artists = data
        .pointer("/artists/items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|artist| {
                    let name = artist.pointer("/profile/name")?.as_str()?;
                    let uri = artist.get("uri").and_then(Value::as_str);
                    Some(ArtistRef {
                        name: name.to_owned().into(),
                        source_id: uri
                            .and_then(|uri| uri.strip_prefix("spotify:artist:"))
                            .map(str::to_owned),
                        spotify_uri: uri.map(str::to_owned),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let release_date = data
        .pointer("/date/isoString")
        .and_then(Value::as_str)
        .and_then(|date| date.get(..10))
        .map(str::to_owned);
    Some(Album {
        provider: Provider::Spotify,
        source_id,
        spotify_uri: Some(uri.to_owned()),
        name: name.to_owned().into(),
        artists,
        release_date,
        artwork_url: cover(data.pointer("/coverArt/sources")?),
        track_count: None,
    })
}

/// The cover nearest 300 pixels, as the rest of Home uses.
fn cover(sources: &Value) -> Option<String> {
    sources
        .as_array()?
        .iter()
        .filter_map(|source| {
            let width = source.get("width")?.as_u64()?;
            Some((width.abs_diff(300), source.get("url")?.as_str()?))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, url)| url.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(uri: &str, name: &str, date: &str, artist: &str) -> Value {
        json!({"content": {"__typename": "AlbumResponseWrapper", "data": {
            "__typename": "Album",
            "uri": uri,
            "name": name,
            "albumType": "SINGLE",
            "date": {"isoString": format!("{date}T00:00:00Z"), "precision": "DAY"},
            "artists": {"items": [{"uri": "spotify:artist:a1", "profile": {"name": artist}}]},
            "coverArt": {"sources": [
                {"url": "https://i.scdn.co/small", "width": 64},
                {"url": "https://i.scdn.co/mid", "width": 300},
                {"url": "https://i.scdn.co/big", "width": 640}
            ]},
        }}})
    }

    fn feed(items: Vec<Value>) -> Value {
        json!({"data": {"whatsNewFeedItems": {"items": items, "totalCount": 0}}})
    }

    #[test]
    fn a_release_is_read_with_its_artists_date_and_nearest_cover() {
        let body = feed(vec![entry(
            "spotify:album:x1",
            "Sure Gets Old",
            "2026-12-18",
            "glaive",
        )]);
        let albums = releases_in(&body, "2026-09-01", 20);
        assert_eq!(albums.len(), 1);
        let album = &albums[0];
        assert_eq!(album.source_id, "x1");
        assert_eq!(album.name.as_ref(), "Sure Gets Old");
        assert_eq!(album.release_date.as_deref(), Some("2026-12-18"));
        assert_eq!(album.artwork_url.as_deref(), Some("https://i.scdn.co/mid"));
        assert_eq!(album.artists[0].name.as_ref(), "glaive");
        assert_eq!(album.artists[0].source_id.as_deref(), Some("a1"));
    }

    #[test]
    fn releases_come_newest_first_and_old_ones_and_non_albums_are_left_out() {
        let episode = json!({"content": {"__typename": "PodcastOrAudiobookResponseWrapper",
            "data": {"uri": "spotify:episode:e1", "name": "Talk"}}});
        let body = feed(vec![
            entry("spotify:album:old", "Old", "2026-01-01", "A"),
            entry("spotify:album:b", "B", "2026-11-20", "A"),
            episode,
            entry("spotify:album:c", "C", "2026-12-18", "A"),
            entry("spotify:album:c", "C", "2026-12-18", "A"),
        ]);
        let albums = releases_in(&body, "2026-09-01", 20);
        let ids: Vec<_> = albums
            .iter()
            .map(|album| album.source_id.as_str())
            .collect();
        assert_eq!(ids, ["c", "b"]);
        assert_eq!(releases_in(&body, "2026-09-01", 1).len(), 1);
    }

    #[test]
    fn an_empty_or_unexpected_answer_gives_no_releases() {
        assert!(releases_in(&feed(vec![]), "2026-09-01", 20).is_empty());
        assert!(releases_in(&json!({"data": null}), "2026-09-01", 20).is_empty());
    }
}
