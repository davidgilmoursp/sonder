//! An artist's releases the way Spotify's own apps list them: popular
//! releases, albums, singles and EPs, and compilations, with "Show all" for the
//! lot, newest first.
//!
//! The shelves come in the artist overview Spotify's pages already ask for
//! (see [`crate::artist_listeners`]), so they cost no request of their own.
//! "Show all" is one persisted query, paged, that the web player also uses for
//! its full discography page. Both come through the playback session, so they
//! are only there while playback is connected; the page keeps its plain
//! release grid otherwise.
use anyhow::{Result, anyhow};
use librespot::core::session::Session;
use serde_json::{Value, json};

use crate::model::{Album, ArtistReleases, Provider, Release, ReleaseKind, ReleasePage};

const ALL_HASH: &str = "5e07d323febb57b4a56a42abbf781490e58764aa45feb6e3dc0591564fc56599";
/// Releases asked for in one page of "Show all".
pub(crate) const PAGE: u32 = 50;
/// A cover of about this many pixels fits a card; a smaller one fits a row.
const CARD_COVER: u64 = 300;
const ROW_COVER: u64 = 64;

/// The shelves in an artist overview answer, or `None` when it has none.
pub(crate) fn shelves_in(body: &Value) -> Option<ArtistReleases> {
    let discography = body.pointer("/data/artistUnion/discography")?;
    let shelf = |key: &str| -> (Vec<Release>, u32) {
        let shelf = discography.get(key);
        let items = shelf
            .and_then(|shelf| shelf.get("items"))
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(release_in).collect())
            .unwrap_or_default();
        let total = shelf
            .and_then(|shelf| shelf.get("totalCount"))
            .and_then(Value::as_u64)
            .map_or(0, |total| u32::try_from(total).unwrap_or(u32::MAX));
        (items, total)
    };
    let (popular, _) = shelf("popularReleasesAlbums");
    let (albums, total_albums) = shelf("albums");
    let (singles, total_singles) = shelf("singles");
    let (compilations, total_compilations) = shelf("compilations");
    let shelves = ArtistReleases {
        popular,
        albums,
        singles,
        compilations,
        total_albums,
        total_singles,
        total_compilations,
    };
    // An answer with nothing on any shelf says nothing useful.
    (!shelves.popular.is_empty()
        || !shelves.albums.is_empty()
        || !shelves.singles.is_empty()
        || !shelves.compilations.is_empty())
    .then_some(shelves)
}

/// One page of "Show all" in an answer.
pub(crate) fn page_in(body: &Value, offset: u32) -> Result<ReleasePage> {
    let all = body
        .pointer("/data/artistUnion/discography/all")
        .ok_or_else(|| anyhow!("Spotify sent no releases"))?;
    let releases: Vec<Release> = all
        .get("items")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(release_in).collect())
        .unwrap_or_default();
    let count = all
        .get("items")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let total = all
        .get("totalCount")
        .and_then(Value::as_u64)
        .map_or(0, |total| u32::try_from(total).unwrap_or(u32::MAX));
    let next = offset.saturating_add(u32::try_from(count).unwrap_or(u32::MAX));
    // A page that gave nothing ends the list, so a short count cannot loop.
    let more = count > 0 && next < total;
    Ok(ReleasePage {
        releases,
        next_offset: more.then_some(next),
        total,
    })
}

/// A release, whether the entry is the release itself or a group of versions
/// of it, of which the first is the one Spotify shows.
fn release_in(item: &Value) -> Option<Release> {
    let item = item
        .pointer("/releases/items/0")
        .or(Some(item))
        .filter(|item| item.get("uri").is_some())?;
    let id = item
        .get("uri")?
        .as_str()?
        .strip_prefix("spotify:album:")?
        .to_owned();
    let name = item.get("name")?.as_str()?;
    let kind = match item.get("type").and_then(Value::as_str) {
        Some("SINGLE" | "EP") => ReleaseKind::Single,
        Some("COMPILATION") => ReleaseKind::Compilation,
        _ => ReleaseKind::Album,
    };
    let sources = item
        .pointer("/coverArt/sources")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    Some(Release {
        album: Album {
            provider: Provider::Spotify,
            spotify_uri: Some(format!("spotify:album:{id}")),
            source_id: id,
            name: name.to_owned().into(),
            artists: Vec::new(),
            release_date: item.get("date").and_then(date_in),
            artwork_url: cover(sources, CARD_COVER),
            track_count: item
                .pointer("/tracks/totalCount")
                .and_then(Value::as_u64)
                .and_then(|count| u32::try_from(count).ok()),
        },
        kind,
        thumb_url: cover(sources, ROW_COVER),
    })
}

/// "2024-10-04", "2024-10" or "2024", as precise as Spotify says.
fn date_in(date: &Value) -> Option<String> {
    let year = date.get("year")?.as_u64()?;
    let part = |key: &str| date.get(key).and_then(Value::as_u64);
    Some(
        match (
            date.get("precision").and_then(Value::as_str),
            part("month"),
            part("day"),
        ) {
            (Some("DAY"), Some(month), Some(day)) => format!("{year:04}-{month:02}-{day:02}"),
            (Some("DAY" | "MONTH"), Some(month), _) => format!("{year:04}-{month:02}"),
            _ => format!("{year:04}"),
        },
    )
}

/// The smallest cover at least `wanted` pixels wide, or the biggest there is.
fn cover(sources: &[Value], wanted: u64) -> Option<String> {
    let sized = |source: &Value| {
        Some((
            source.get("width")?.as_u64()?,
            source.get("url")?.as_str()?.to_owned(),
        ))
    };
    let mut covers: Vec<(u64, String)> = sources.iter().filter_map(sized).collect();
    covers.sort_by_key(|(width, _)| *width);
    covers
        .iter()
        .find(|(width, _)| *width >= wanted)
        .or(covers.last())
        .map(|(_, url)| url.clone())
}

/// One page of every release, newest first.
pub(crate) async fn all(session: &Session, source_id: &str, offset: u32) -> Result<ReleasePage> {
    let body = crate::artist_listeners::query(
        session,
        "queryArtistDiscographyAll",
        ALL_HASH,
        json!({
            "uri": format!("spotify:artist:{source_id}"),
            "offset": offset,
            "limit": PAGE,
            "order": "DATE_DESC"
        }),
    )
    .await?;
    page_in(&body, offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(id: &str, name: &str, kind: &str, year: u64, tracks: u64) -> Value {
        json!({
            "uri": format!("spotify:album:{id}"),
            "name": name,
            "type": kind,
            "date": {"year": year, "month": 10, "day": 4, "precision": "DAY"},
            "tracks": {"totalCount": tracks},
            "coverArt": {"sources": [
                {"url": "https://img/300", "width": 300, "height": 300},
                {"url": "https://img/64", "width": 64, "height": 64},
                {"url": "https://img/640", "width": 640, "height": 640}
            ]}
        })
    }

    fn grouped(item: Value) -> Value {
        json!({"releases": {"items": [item]}})
    }

    #[test]
    fn the_overview_fills_each_shelf_and_counts_what_is_beyond_it() {
        let body = json!({"data": {"artistUnion": {"discography": {
            "popularReleasesAlbums": {"totalCount": 20, "items": [
                album("a", "Parachutes", "ALBUM", 2000, 10)
            ]},
            "albums": {"totalCount": 17, "items": [grouped(album("b", "Moon Music", "ALBUM", 2024, 10))]},
            "singles": {"totalCount": 104, "items": [
                grouped(album("c", "ALL MY LOVE", "SINGLE", 2025, 3)),
                grouped(album("d", "Night Drive", "SINGLE", 2025, 5))
            ]},
            "compilations": {"totalCount": 0, "items": []},
            "latest": null
        }}}});
        let shelves = shelves_in(&body).unwrap();
        assert_eq!(shelves.popular.len(), 1);
        assert_eq!(shelves.popular[0].album.name, "Parachutes");
        assert_eq!(shelves.albums[0].album.source_id, "b");
        assert_eq!(shelves.singles.len(), 2);
        assert_eq!(
            (
                shelves.total_albums,
                shelves.total_singles,
                shelves.total_compilations
            ),
            (17, 104, 0)
        );
        // A grouped entry shows its first version.
        assert_eq!(
            shelves.singles[0].album.release_date.as_deref(),
            Some("2025-10-04")
        );
        assert_eq!(shelves.singles[0].album.track_count, Some(3));
    }

    #[test]
    fn an_ep_is_a_single_of_four_to_six_songs() {
        let body = json!({"data": {"artistUnion": {"discography": {"singles": {"totalCount": 3, "items": [
            grouped(album("a", "One", "SINGLE", 2025, 1)),
            grouped(album("b", "Four", "SINGLE", 2025, 4)),
            grouped(album("c", "Seven", "SINGLE", 2025, 7))
        ]}}}}});
        let labels: Vec<_> = shelves_in(&body)
            .unwrap()
            .singles
            .iter()
            .map(Release::label)
            .collect();
        assert_eq!(labels, ["Single", "EP", "Single"]);
    }

    #[test]
    fn covers_are_the_right_size_for_a_card_and_for_a_row() {
        let release = release_in(&album("a", "A", "ALBUM", 2020, 9)).unwrap();
        assert_eq!(
            release.album.artwork_url.as_deref(),
            Some("https://img/300")
        );
        assert_eq!(release.thumb_url.as_deref(), Some("https://img/64"));
        // Only a small cover is better than none.
        let small = json!({"uri": "spotify:album:a", "name": "A", "type": "ALBUM",
            "coverArt": {"sources": [{"url": "https://img/64", "width": 64}]}});
        assert_eq!(
            release_in(&small).unwrap().album.artwork_url.as_deref(),
            Some("https://img/64")
        );
    }

    #[test]
    fn a_date_is_as_precise_as_spotify_says() {
        let date = |value: Value| date_in(&value);
        assert_eq!(
            date(json!({"year": 2000, "month": 7, "day": 10, "precision": "DAY"})).as_deref(),
            Some("2000-07-10")
        );
        assert_eq!(
            date(json!({"year": 2000, "month": 7, "precision": "MONTH"})).as_deref(),
            Some("2000-07")
        );
        assert_eq!(
            date(json!({"year": 2000, "precision": "YEAR"})).as_deref(),
            Some("2000")
        );
        assert_eq!(date(json!({"precision": "YEAR"})), None);
    }

    #[test]
    fn entries_that_are_not_albums_or_have_no_name_are_left_out() {
        let body = json!({"data": {"artistUnion": {"discography": {"albums": {"totalCount": 3, "items": [
            grouped(json!({"uri": "spotify:track:x", "name": "Not an album"})),
            grouped(json!({"uri": "spotify:album:y"})),
            grouped(album("z", "Real", "ALBUM", 2020, 8))
        ]}}}}});
        let shelves = shelves_in(&body).unwrap();
        assert_eq!(shelves.albums.len(), 1);
        assert_eq!(shelves.albums[0].album.source_id, "z");
    }

    #[test]
    fn an_answer_with_no_releases_has_no_shelves() {
        assert_eq!(shelves_in(&json!({})), None);
        let empty = json!({"data": {"artistUnion": {"discography": {
            "albums": {"totalCount": 0, "items": []}
        }}}});
        assert_eq!(shelves_in(&empty), None);
    }

    #[test]
    fn show_all_pages_continue_until_the_total_and_never_loop() {
        let items: Vec<Value> = (0..3)
            .map(|index| grouped(album(&format!("id{index}"), "R", "ALBUM", 2020, 9)))
            .collect();
        let body = json!({"data": {"artistUnion": {"discography": {"all": {
            "totalCount": 7, "items": items
        }}}}});
        let page = page_in(&body, 0).unwrap();
        assert_eq!(page.releases.len(), 3);
        assert_eq!(page.total, 7);
        assert_eq!(page.next_offset, Some(3));
        let last = page_in(&body, 4).unwrap();
        assert_eq!(last.next_offset, None, "7 is reached");
        let empty = json!({"data": {"artistUnion": {"discography": {"all": {
            "totalCount": 7, "items": []
        }}}}});
        assert_eq!(page_in(&empty, 3).unwrap().next_offset, None);
        assert!(page_in(&json!({}), 0).is_err());
    }
}
