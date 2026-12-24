//! What Spotify shows on its own artist and album pages but does not give the
//! Web API: an artist's monthly listeners and wide banner, and every song's
//! play count. They come from the same private Pathfinder service as Made for you, through the
//! playback session, so they are only there while playback is connected; the
//! pages simply leave them out otherwise.
//!
//! One `queryArtistOverview` request answers the listeners, the banner and the
//! plays of the popular songs together, and one `getAlbum` request the plays of a whole
//! album, as they do for Spotify's own pages.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use librespot::core::session::Session;
use serde_json::{Value, json};

use crate::model::{ArtistOverview, TrackPlays};

const ENDPOINT: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
const OVERVIEW_HASH: &str = "4bc52527bb77a5f8bbb9afe491e9aa725698d29ab73bff58d49169ee29800167";
const ALBUM_HASH: &str = "469874edcad37b7a379d4f22f0083a49ea3d6ae097916120d9bbe3e36ca79e9d";
/// Songs asked for in one album read; longer albums show plays for these.
const ALBUM_SONGS: u32 = 300;
/// Listener counts move slowly; an hour is plenty.
const KEEP: Duration = Duration::from_secs(60 * 60);
/// Artists kept, so a long session cannot grow this without end.
const KEPT_ARTISTS: usize = 64;

type Remembered = HashMap<String, (Instant, ArtistOverview)>;
type RememberedAlbums = HashMap<String, (Instant, TrackPlays)>;

fn remembered() -> &'static Mutex<Remembered> {
    static REMEMBERED: OnceLock<Mutex<Remembered>> = OnceLock::new();
    REMEMBERED.get_or_init(Mutex::default)
}

fn remembered_albums() -> &'static Mutex<RememberedAlbums> {
    static REMEMBERED: OnceLock<Mutex<RememberedAlbums>> = OnceLock::new();
    REMEMBERED.get_or_init(Mutex::default)
}

/// One persisted query through the session, as the answer's JSON.
pub(crate) async fn query(
    session: &Session,
    name: &str,
    hash: &str,
    variables: Value,
) -> Result<Value> {
    crate::made_for_you::wait_until_ready(session).await?;
    let (token, client_token) = crate::made_for_you::private_tokens(session).await?;
    let query = json!({
        "operationName": name,
        "variables": variables,
        "extensions": {"persistedQuery": {"version": 1, "sha256Hash": hash}}
    });
    let response = crate::made_for_you::client()?
        .post(ENDPOINT)
        .bearer_auth(&token)
        .header("client-token", client_token)
        .header("content-type", "application/json")
        .body(query.to_string())
        .send()
        .await
        .map_err(|error| anyhow!("{name} request failed: {}", error.without_url()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("{name} answered {status}"));
    }
    serde_json::from_slice(
        &response
            .bytes()
            .await
            .map_err(|error| anyhow!("{name} was cut short: {}", error.without_url()))?,
    )
    .map_err(|_| anyhow!("{name} was not JSON"))
}

/// The artist's monthly listeners and the plays of their popular songs; each
/// is left out when Spotify does not say.
pub(crate) async fn overview(session: &Session, source_id: &str) -> Result<ArtistOverview> {
    if let Some((at, count)) = remembered()
        .lock()
        .unwrap_or_else(|lock| lock.into_inner())
        .get(source_id)
        && at.elapsed() < KEEP
    {
        return Ok(count.clone());
    }
    let body = query(
        session,
        "queryArtistOverview",
        OVERVIEW_HASH,
        json!({
            "uri": format!("spotify:artist:{source_id}"),
            "locale": "",
            "includePrerelease": true
        }),
    )
    .await?;
    let found = ArtistOverview {
        monthly_listeners: listeners_in(&body),
        banner_url: banner_in(&body),
        plays: plays_in(&body, "/data/artistUnion/discography/topTracks/items"),
        releases: crate::discography::shelves_in(&body),
    };
    let mut kept = remembered().lock().unwrap_or_else(|lock| lock.into_inner());
    if kept.len() >= KEPT_ARTISTS {
        kept.clear();
    }
    kept.insert(source_id.to_owned(), (Instant::now(), found.clone()));
    Ok(found)
}

/// The plays of every song of an album, by song id.
pub(crate) async fn album_plays(session: &Session, source_id: &str) -> Result<TrackPlays> {
    if let Some((at, plays)) = remembered_albums()
        .lock()
        .unwrap_or_else(|lock| lock.into_inner())
        .get(source_id)
        && at.elapsed() < KEEP
    {
        return Ok(plays.clone());
    }
    let body = query(
        session,
        "getAlbum",
        ALBUM_HASH,
        json!({
            "uri": format!("spotify:album:{source_id}"),
            "locale": "",
            "offset": 0,
            "limit": ALBUM_SONGS
        }),
    )
    .await?;
    let plays = plays_in(&body, "/data/albumUnion/tracks/items");
    let mut kept = remembered_albums()
        .lock()
        .unwrap_or_else(|lock| lock.into_inner());
    if kept.len() >= KEPT_ARTISTS {
        kept.clear();
    }
    kept.insert(source_id.to_owned(), (Instant::now(), plays.clone()));
    Ok(plays)
}

/// Play counts under `items`, whose entries each hold a `track` with a `uri`
/// and a `playcount` (a number, or a string of digits).
fn plays_in(body: &Value, items: &str) -> TrackPlays {
    let found = body
        .pointer(items)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let track = item.get("track")?;
            let id = track.get("uri")?.as_str()?.strip_prefix("spotify:track:")?;
            let plays = match track.get("playcount")? {
                Value::String(text) => text.parse().ok()?,
                other => other.as_u64()?,
            };
            Some((id.to_owned(), plays))
        })
        .collect();
    Arc::new(found)
}

/// The banner in an overview answer: the widest of its sizes.
fn banner_in(body: &Value) -> Option<String> {
    body.pointer("/data/artistUnion/visuals/headerImage/sources")?
        .as_array()?
        .iter()
        .max_by_key(|source| {
            source
                .get("maxWidth")
                .or_else(|| source.get("width"))
                .and_then(Value::as_u64)
        })
        .and_then(|source| source.get("url")?.as_str())
        .filter(|url| url.starts_with("https://"))
        .map(str::to_owned)
}

/// The count in an overview answer: a number, or a string of digits.
fn listeners_in(body: &Value) -> Option<u64> {
    match body.pointer("/data/artistUnion/stats/monthlyListeners")? {
        Value::String(text) => text.parse().ok(),
        other => other.as_u64(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs a signed-in Sonder on this machine and the network"]
    fn probe_overview() {
        let id = std::env::var("SONDER_PROBE_ARTIST")
            .unwrap_or_else(|_| "4gzpq5DPGxSnKTe4SA8HAU".into());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let playback = crate::playback::BuiltIn::reconnect().await.unwrap();
            let session = playback.session_for_probe();
            crate::made_for_you::wait_until_ready(session).await.unwrap();
            let (token, client_token) = crate::made_for_you::private_tokens(session).await.unwrap();
            let query = match std::env::var("SONDER_PROBE_OP") {
                Ok(op) => json!({"operationName":op,"variables":{"uri":format!("spotify:album:{id}"),"locale":"","offset":0,"limit":50},"extensions":{"persistedQuery":{"version":1,"sha256Hash":std::env::var("SONDER_PROBE_HASH").unwrap()}}}),
                Err(_) => json!({"operationName":"queryArtistOverview","variables":{"uri":format!("spotify:artist:{id}"),"locale":"","includePrerelease":true},"extensions":{"persistedQuery":{"version":1,"sha256Hash":OVERVIEW_HASH}}}),
            };
            let body = crate::made_for_you::client().unwrap().post(ENDPOINT).bearer_auth(&token).header("client-token", client_token).header("content-type","application/json").body(query.to_string()).send().await.unwrap().bytes().await.unwrap().to_vec();
            let body: Value = serde_json::from_slice(&body).unwrap();
            std::fs::write(std::env::var("SONDER_PROBE_OUT").unwrap_or_else(|_| "probe.json".into()), serde_json::to_string_pretty(&body).unwrap()).unwrap();
        });
    }

    #[test]
    #[ignore = "needs a signed-in Sonder on this machine and the network"]
    fn probe_discography_all() {
        let id = std::env::var("SONDER_PROBE_ARTIST")
            .unwrap_or_else(|_| "4gzpq5DPGxSnKTe4SA8HAU".into());
        let order = std::env::var("SONDER_PROBE_ORDER").unwrap_or_else(|_| "DATE_DESC".into());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let playback = crate::playback::BuiltIn::reconnect().await.unwrap();
            let session = playback.session_for_probe();
            let body = query(
                session,
                "queryArtistDiscographyAll",
                "5e07d323febb57b4a56a42abbf781490e58764aa45feb6e3dc0591564fc56599",
                json!({"uri": format!("spotify:artist:{id}"), "offset": 0, "limit": 20, "order": order}),
            )
            .await;
            let out = std::env::var("SONDER_PROBE_OUT").unwrap_or_else(|_| "probe.json".into());
            match body {
                Ok(body) => std::fs::write(out, serde_json::to_string_pretty(&body).unwrap()).unwrap(),
                Err(error) => std::fs::write(out, format!("ERROR {error}")).unwrap(),
            }
        });
    }

    #[test]
    #[ignore = "needs a signed-in Sonder on this machine and the network"]
    fn probe_whats_new() {
        let variables = std::env::var("SONDER_PROBE_VARS")
            .unwrap_or_else(|_| r#"{"offset":0,"limit":50,"onlyUnPlayedItems":false}"#.into());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let playback = crate::playback::BuiltIn::reconnect().await.unwrap();
            let session = playback.session_for_probe();
            let body = query(
                session,
                "queryWhatsNewFeed",
                "d889c8c936ab192af8ced595427f5ba2acdf63478fdc0a181c8d477f8322630e",
                serde_json::from_str(&variables).unwrap(),
            )
            .await;
            let out = std::env::var("SONDER_PROBE_OUT").unwrap_or_else(|_| "probe.json".into());
            match body {
                Ok(body) => {
                    std::fs::write(out, serde_json::to_string_pretty(&body).unwrap()).unwrap()
                }
                Err(error) => std::fs::write(out, format!("ERROR {error}")).unwrap(),
            }
        });
    }

    #[test]
    fn plays_are_read_by_song_id() {
        let body = json!({"data": {"albumUnion": {"tracks": {"items": [
            {"track": {"uri": "spotify:track:a", "playcount": "1234567"}},
            {"track": {"uri": "spotify:track:b", "playcount": 9}},
            {"track": {"uri": "spotify:track:c"}},
            {"track": {"uri": "spotify:episode:d", "playcount": "5"}},
        ]}}}});
        let plays = plays_in(&body, "/data/albumUnion/tracks/items");
        assert_eq!(plays.len(), 2);
        assert_eq!(plays["a"], 1_234_567);
        assert_eq!(plays["b"], 9);
        assert!(plays_in(&json!({}), "/data/albumUnion/tracks/items").is_empty());
    }

    #[test]
    fn the_widest_banner_is_taken_and_an_artist_may_have_none() {
        let body =
            |header: Value| json!({"data": {"artistUnion": {"visuals": {"headerImage": header}}}});
        let sources = json!({"sources": [
            {"url": "https://i.scdn.co/image/small", "maxWidth": 640, "maxHeight": 274},
            {"url": "https://i.scdn.co/image/wide", "maxWidth": 2660, "maxHeight": 1140},
        ]});
        assert_eq!(
            banner_in(&body(sources)).as_deref(),
            Some("https://i.scdn.co/image/wide")
        );
        assert_eq!(banner_in(&body(json!(null))), None);
        assert_eq!(banner_in(&body(json!({"sources": []}))), None);
        assert_eq!(banner_in(&json!({})), None);
    }

    #[test]
    fn the_count_is_read_as_a_number_or_digits() {
        let body =
            |value: Value| json!({"data": {"artistUnion": {"stats": {"monthlyListeners": value}}}});
        assert_eq!(listeners_in(&body(json!(8_123_456))), Some(8_123_456));
        assert_eq!(listeners_in(&body(json!("8123456"))), Some(8_123_456));
        assert_eq!(listeners_in(&body(json!("many"))), None);
        assert_eq!(listeners_in(&json!({})), None);
    }
}
