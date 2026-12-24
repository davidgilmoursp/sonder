//! Spotify's personalized Home shelves, "Made for you" and "Your top mixes".
//!
//! Spotify closed its recommendation and algorithmic-playlist endpoints to new
//! Web API apps, so these two shelves are read the way Spotify's own clients
//! read them: the private Pathfinder `homeSection` query, signed with the
//! playback session's tokens plus a Web API token as `sp_t`. The contract
//! follows Psst's homeSection integration (jpochyla/psst#745) through
//! Spotifast's reader (MIT). It is not part of the published API and can
//! change without notice, so every failure here only hides the shelves.

use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, bail};
use librespot::core::session::Session;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::model::{HomeMix, HomeMixes, Playlist, Provider};

/// The playback session is not up yet, as at launch. Not a failure of the
/// read itself: the page asks again once playback has connected.
#[derive(Debug)]
pub(crate) struct PlaybackNotConnected;

impl PlaybackNotConnected {
    /// What the error says; the page, which only receives text, looks for it.
    pub(crate) const MESSAGE: &'static str = "Spotify playback is not connected";
}

impl std::fmt::Display for PlaybackNotConnected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(Self::MESSAGE)
    }
}

impl std::error::Error for PlaybackNotConnected {}

const ENDPOINT: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
const MADE_FOR_YOU: &str = "spotify:section:0JQ5DAUnp4wcj0bCb3wh3S";
const TOP_MIXES: &str = "spotify:section:0JQ5DAnM3wGh0gz1MXnu89";
const QUERY_HASH: &str = "eb3fba2d388cf4fc4d696b1757a58584e9538a3b515ea742e9cc9465807340be";
/// Spotify DJ is a special context that librespot cannot play as a playlist.
const DJ_URI: &str = "spotify:playlist:37i9dQZF1EYkqdzj48dyYq";
const CACHE_AGE: Duration = Duration::from_secs(10 * 60);
const PAGE_SIZE: usize = 20;
const MAX_PAGES: usize = 10;
const DEFAULT_COOLDOWN: Duration = Duration::from_secs(30);

/// What one account's last read answered, and any pause Spotify asked for.
#[derive(Default)]
struct State {
    account: String,
    cached: Option<(Instant, HomeMixes)>,
    cooldown: Option<(Instant, Duration)>,
}

/// One lock around the whole read, so concurrent Home loads share one answer.
fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Mutex::default)
}

/// No user agent on purpose: tried against the live service, Spotify answers
/// this request with 403 "Client/request not allowed" when it carries an
/// unfamiliar one ("Sonder/x.y.z") and with 200 when it carries none.
///
/// One client for the whole process, so requests reuse connections instead of
/// building a TLS configuration and a new handshake each time.
pub(crate) fn client() -> Result<reqwest::Client> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    let built = reqwest::Client::builder()
        .use_rustls_tls()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .build()?;
    Ok(CLIENT.get_or_init(|| built).clone())
}

/// Both shelves for the session's account, from memory when read lately.
/// `web_token` is a current Web API access token.
pub(crate) async fn load(session: &Session, web_token: String, force: bool) -> Result<HomeMixes> {
    wait_until_ready(session).await?;
    let mut state = state().lock().await;
    let account = session.username();
    if state.account != account {
        *state = State {
            account,
            ..State::default()
        };
    }
    if let Some((at, mixes)) = &state.cached
        && !force
        && at.elapsed() < CACHE_AGE
    {
        return Ok(mixes.clone());
    }
    if let Some((at, wait)) = state.cooldown
        && at.elapsed() < wait
    {
        bail!("Spotify asked for a pause before the next Home read");
    }
    let (mixes, wait) = tokio::time::timeout(Duration::from_secs(60), fetch(session, &web_token))
        .await
        .context("Made for you took too long to load")?;
    if let Some(wait) = wait {
        state.cooldown = Some((Instant::now(), wait));
    }
    let mixes = mixes?;
    state.cached = Some((Instant::now(), mixes.clone()));
    Ok(mixes)
}

/// The two tokens every private read carries, asked for together: the bearer
/// token and the client token are independent requests.
pub(crate) async fn private_tokens(session: &Session) -> Result<(String, String)> {
    let (token, client_token) = tokio::try_join!(
        async {
            session
                .login5()
                .auth_token()
                .await
                .map_err(|_| anyhow!("could not authorize the playback session"))
        },
        async {
            session
                .spclient()
                .client_token()
                .await
                .map_err(|_| anyhow!("could not get a client token"))
        }
    )?;
    Ok((token.access_token, client_token))
}

/// The session announces the account's country a moment after it connects,
/// and Spotify refuses the query without it. Waits for that, then gives up
/// as "not connected" so the page asks again later.
pub(crate) async fn wait_until_ready(session: &Session) -> Result<()> {
    for _ in 0..40 {
        if !session.is_invalid() && !session.country().is_empty() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Err(PlaybackNotConnected.into())
}

async fn fetch(session: &Session, web_token: &str) -> (Result<HomeMixes>, Option<Duration>) {
    let tokens = async {
        let client = client()?;
        let (token, client_token) = private_tokens(session).await?;
        Ok::<_, anyhow::Error>((client, token, client_token))
    }
    .await;
    let (client, token, client_token) = match tokens {
        Ok(tokens) => tokens,
        Err(error) => return (Err(error), None),
    };
    let country = session.country();
    let timezone = iana_time_zone::get_timezone().unwrap_or_else(|_| "UTC".to_owned());
    let request = Request {
        client: &client,
        token: &token,
        client_token: &client_token,
        country: &country,
        timezone: &timezone,
        web_token,
    };
    let (made_for_you, top_mixes) = tokio::join!(
        read_section(&request, MADE_FOR_YOU),
        read_section(&request, TOP_MIXES)
    );
    let wait = [&made_for_you, &top_mixes]
        .into_iter()
        .filter_map(|result| match result {
            Err(SectionError::RateLimited(wait)) => Some(*wait),
            _ => None,
        })
        .max();
    // Made for you is the page's reason to ask; Your top mixes may be missing
    // on its own.
    let mixes = made_for_you
        .map_err(SectionError::into_error)
        .map(|made_for_you| HomeMixes {
            made_for_you,
            top_mixes: top_mixes.unwrap_or_default(),
        });
    (mixes, wait)
}

struct Request<'a> {
    client: &'a reqwest::Client,
    token: &'a str,
    client_token: &'a str,
    country: &'a str,
    timezone: &'a str,
    web_token: &'a str,
}

enum SectionError {
    RateLimited(Duration),
    Failed(anyhow::Error),
}

impl SectionError {
    fn into_error(self) -> anyhow::Error {
        match self {
            Self::RateLimited(_) => anyhow!("Spotify is rate limiting the Home read"),
            Self::Failed(error) => error,
        }
    }
}

impl From<anyhow::Error> for SectionError {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

/// Reads every page of one section, in Spotify's order.
async fn read_section(request: &Request<'_>, section: &str) -> Result<Vec<HomeMix>, SectionError> {
    let mut mixes = Vec::new();
    let mut seen = HashSet::new();
    for page in 0..MAX_PAGES {
        let offset = page * PAGE_SIZE;
        let response = request
            .client
            .post(ENDPOINT)
            .bearer_auth(request.token)
            .header("client-token", request.client_token)
            .header("content-type", "application/json")
            .body(query(request, section, offset).to_string())
            .send()
            .await
            .map_err(|error| anyhow!("Home request failed: {}", error.without_url()))?;
        let status = response.status();
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let wait = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok())
                .map_or(DEFAULT_COOLDOWN, Duration::from_secs);
            return Err(SectionError::RateLimited(wait));
        }
        if !status.is_success() {
            let body = response.bytes().await.unwrap_or_default();
            let snippet: String = String::from_utf8_lossy(&body).chars().take(300).collect();
            return Err(anyhow!("Home request answered {status}: {snippet}").into());
        }
        let body: Value = serde_json::from_slice(
            &response
                .bytes()
                .await
                .map_err(|error| anyhow!("Home answer was cut short: {}", error.without_url()))?,
        )
        .map_err(|_| anyhow!("Home answer was not JSON"))?;
        let page = parse_page(&body)?;
        let more = page.more(offset);
        let had_mixes = !page.mixes.is_empty();
        let mut added = 0;
        for mix in page.mixes {
            if seen.insert(mix.playlist.source_id.clone()) {
                mixes.push(mix);
                added += 1;
            }
        }
        if !more {
            return Ok(mixes);
        }
        // A repeated page must not spin forever or pass a prefix off as whole.
        if added == 0 && had_mixes {
            return Err(anyhow!("Home repeated a page").into());
        }
    }
    Err(anyhow!("Home had too many pages").into())
}

fn query(request: &Request<'_>, section: &str, offset: usize) -> Value {
    json!({
        "operationName": "homeSection",
        "variables": {
            "uri": section,
            "country": request.country,
            "timeZone": request.timezone,
            "sp_t": request.web_token,
            "sectionItemsLimit": PAGE_SIZE,
            "sectionItemsOffset": offset
        },
        "extensions": {"persistedQuery": {"version": 1, "sha256Hash": QUERY_HASH}}
    })
}

struct ShelfPage {
    mixes: Vec<HomeMix>,
    count: usize,
    total: Option<usize>,
}

impl ShelfPage {
    /// Counts raw cards, so skipped card types do not cut paging short.
    fn more(&self, offset: usize) -> bool {
        self.count > 0
            && self.total.map_or(self.count == PAGE_SIZE, |total| {
                offset.saturating_add(self.count) < total
            })
    }
}

/// Keeps Spotify's order and its localized titles. Cards that are not
/// playlists are skipped.
fn parse_page(body: &Value) -> Result<ShelfPage> {
    if body
        .get("errors")
        .is_some_and(|errors| !errors.is_null() && errors.as_array().is_none_or(|e| !e.is_empty()))
    {
        bail!("Home answered with errors");
    }
    let sections = body
        .pointer("/data/homeSections/sections")
        .and_then(Value::as_array)
        .filter(|sections| !sections.is_empty())
        .context("Home answered without sections")?;
    let mut mixes = Vec::new();
    let mut count = 0;
    let mut total = Some(0usize);
    for section in sections {
        let items = section
            .pointer("/sectionItems/items")
            .and_then(Value::as_array)
            .context("Home section has no items")?;
        count += items.len();
        total = total.and_then(|sum| {
            let section_total = section
                .pointer("/sectionItems/totalCount")
                .and_then(Value::as_u64)?;
            Some(sum + usize::try_from(section_total).ok()?)
        });
        mixes.extend(
            items
                .iter()
                .filter_map(|item| mix(item.pointer("/content/data")?)),
        );
    }
    Ok(ShelfPage {
        mixes,
        count,
        total,
    })
}

fn mix(data: &Value) -> Option<HomeMix> {
    if data.get("__typename")?.as_str()? != "Playlist" {
        return None;
    }
    let uri = data.get("uri")?.as_str()?;
    if uri == DJ_URI {
        return None;
    }
    let id = uri
        .strip_prefix("spotify:playlist:")
        .filter(|id| id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric()))?;
    let name = data.get("name")?.as_str()?;
    // The widest cover Spotify offers over https.
    let artwork_url = data
        .pointer("/images/items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|image| image.get("sources")?.as_array())
        .flatten()
        .filter_map(|source| {
            let url = source.get("url")?.as_str()?;
            let width = source.get("width").and_then(Value::as_u64).unwrap_or(0);
            url.starts_with("https://").then(|| (width, url.to_owned()))
        })
        .max_by_key(|(width, _)| *width)
        .map(|(_, url)| url);
    let owner = data
        .pointer("/ownerV2/data/name")
        .and_then(Value::as_str)
        .unwrap_or("Spotify");
    let description = data
        .get("description")
        .and_then(Value::as_str)
        .map(strip_markup)
        .filter(|text| !text.is_empty());
    Some(HomeMix {
        playlist: Playlist {
            provider: Provider::Spotify,
            source_id: id.to_owned(),
            name: name.to_owned().into(),
            owner: owner.to_owned().into(),
            track_count: 0,
            artwork_url,
        },
        description,
    })
}

/// Spotify's descriptions carry links as HTML, and entities for punctuation.
fn strip_markup(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut in_tag = false;
    for character in text.chars() {
        match character {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => plain.push(character),
            _ => {}
        }
    }
    plain
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .trim()
        .to_owned()
}

/// How many songs one session-read page holds. A made-for-you playlist is
/// about this long, so it opens in one request.
const SESSION_PAGE: usize = 50;

/// One page of a playlist read through the playback session. The Web API
/// refuses Spotify's own algorithmic playlists to apps like this one, but the
/// session lists their songs, and those songs resolve by id like any other.
pub(crate) async fn session_playlist_page(
    session: &Session,
    spotify: &crate::spotify::Spotify,
    source_id: &str,
    offset: u32,
) -> Result<crate::model::PlaylistTrackPage> {
    use librespot::{
        core::SpotifyUri,
        metadata::{Metadata as _, Playlist as SessionPlaylist},
    };

    let uris = match cached_playlist_uris(source_id) {
        Some(uris) => uris,
        None => {
            let uri = SpotifyUri::from_uri(&format!("spotify:playlist:{source_id}"))
                .context("invalid playlist id")?;
            let list = SessionPlaylist::get(session, &uri).await.map_err(|error| {
                anyhow!("the playback session could not read this playlist: {error}")
            })?;
            let uris: Arc<[String]> = list
                .tracks()
                .filter_map(|uri| uri.to_uri().ok())
                .filter(|uri| uri.starts_with("spotify:track:"))
                .collect();
            remember_playlist_uris(source_id, &uris);
            uris
        }
    };
    let total = u32::try_from(uris.len()).unwrap_or(u32::MAX);
    let start = (offset as usize).min(uris.len());
    let end = (start + SESSION_PAGE).min(uris.len());
    let window = &uris[start..end];
    // One metadata request over the session, as Spotify's own apps make. The
    // Web API has no batch lookup, so it needs a request per song and was
    // what made these playlists slow to open.
    let tracks = match session_tracks(session, window).await {
        Ok(tracks) if !tracks.is_empty() || window.is_empty() => tracks,
        other => {
            if let Err(error) = other {
                log::info!("playlist: session track details failed: {error:#}");
            }
            spotify.resolve_playable_track_uris_wide(window).await?
        }
    };
    let source_offsets = tracks
        .iter()
        .map(|track| {
            let position = window
                .iter()
                .position(|uri| uri.rsplit(':').next() == Some(track.source_id.as_str()))
                .unwrap_or(0);
            u32::try_from(start + position).unwrap_or(u32::MAX)
        })
        .collect();
    Ok(crate::model::PlaylistTrackPage {
        tracks,
        source_offsets,
        next_offset: (end < uris.len()).then(|| u32::try_from(end).unwrap_or(u32::MAX)),
        total,
    })
}

/// The song list of a playlist read lately, so scrolling through it asks the
/// session for each screenful of details but not for the whole list again.
type PlaylistUris = std::sync::Mutex<Vec<(String, Instant, Arc<[String]>)>>;

fn playlist_uri_cache() -> &'static PlaylistUris {
    static CACHE: OnceLock<PlaylistUris> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

const PLAYLIST_URIS_KEPT: usize = 6;
const PLAYLIST_URIS_FRESH: Duration = Duration::from_secs(120);

fn cached_playlist_uris(source_id: &str) -> Option<Arc<[String]>> {
    playlist_uri_cache()
        .lock()
        .unwrap_or_else(|lock| lock.into_inner())
        .iter()
        .find(|(id, at, _)| id == source_id && at.elapsed() < PLAYLIST_URIS_FRESH)
        .map(|(_, _, uris)| uris.clone())
}

fn remember_playlist_uris(source_id: &str, uris: &Arc<[String]>) {
    let mut cache = playlist_uri_cache()
        .lock()
        .unwrap_or_else(|lock| lock.into_inner());
    cache.retain(|(id, ..)| id != source_id);
    cache.push((source_id.to_owned(), Instant::now(), uris.clone()));
    if cache.len() > PLAYLIST_URIS_KEPT {
        cache.remove(0);
    }
}

/// One metadata request over the playback session for every entity in `uris`
/// of one `kind`: each answer's URI and raw message bytes, in no set order.
/// Entities Spotify has no record of are left out.
async fn extended_metadata(
    session: &Session,
    uris: &[String],
    kind: librespot::protocol::extension_kind::ExtensionKind,
) -> Result<Vec<(String, Vec<u8>)>> {
    use librespot::protocol::extended_metadata::{
        BatchedEntityRequest, EntityRequest, ExtensionQuery,
    };
    use protobuf::EnumOrUnknown;

    let mut request = BatchedEntityRequest::new();
    for uri in uris {
        request.entity_request.push(EntityRequest {
            entity_uri: uri.clone(),
            query: vec![ExtensionQuery {
                extension_kind: EnumOrUnknown::new(kind),
                ..Default::default()
            }],
            ..Default::default()
        });
    }
    let response = session
        .spclient()
        .get_extended_metadata(request)
        .await
        .map_err(|error| anyhow!("the playback session could not read details: {error}"))?;
    let mut found = Vec::new();
    for array in response.extended_metadata {
        if !matches!(array.header.provider_error_status, 0 | 200) {
            bail!(
                "metadata provider answered {}",
                array.header.provider_error_status
            );
        }
        if array.extension_kind.enum_value() != Ok(kind) {
            continue;
        }
        for data in array.extension_data {
            if !matches!(data.header.status_code, 0 | 200) {
                continue;
            }
            if let Some(any) = data.extension_data.as_ref() {
                found.push((data.entity_uri, any.value.clone()));
            }
        }
    }
    Ok(found)
}

/// Details for `uris` in one metadata request over the playback session, in
/// the order asked. Songs Spotify has no record of are left out.
pub(crate) async fn session_tracks(
    session: &Session,
    uris: &[String],
) -> Result<Vec<crate::model::Track>> {
    use librespot::{metadata::Track as SessionTrack, protocol::extension_kind::ExtensionKind};
    use protobuf::Message as _;

    let mut found = std::collections::HashMap::new();
    for (uri, bytes) in extended_metadata(session, uris, ExtensionKind::TRACK_V4).await? {
        let Ok(message) = librespot::protocol::metadata::Track::parse_from_bytes(&bytes) else {
            continue;
        };
        let Ok(track) = SessionTrack::try_from(&message) else {
            continue;
        };
        found.insert(uri, track);
    }
    Ok(uris
        .iter()
        .filter_map(|uri| found.get(uri))
        .filter_map(model_track)
        .collect())
}

/// Details for albums in one metadata request over the playback session.
async fn session_albums(session: &Session, uris: &[String]) -> Result<Vec<crate::model::Album>> {
    use librespot::{metadata::Album as SessionAlbum, protocol::extension_kind::ExtensionKind};
    use protobuf::Message as _;

    let mut albums = Vec::new();
    for (_, bytes) in extended_metadata(session, uris, ExtensionKind::ALBUM_V4).await? {
        let Ok(message) = librespot::protocol::metadata::Album::parse_from_bytes(&bytes) else {
            continue;
        };
        if let Ok(album) = SessionAlbum::try_from(&message)
            && let Some(album) = model_album(&album)
        {
            albums.push(album);
        }
    }
    Ok(albums)
}

/// An album and its songs through the playback session, for when the Web API
/// is rate limited. The same shape as the Web API's answer.
pub(crate) async fn session_album(
    session: &Session,
    source_id: &str,
) -> Result<(crate::model::Album, Vec<crate::model::Track>)> {
    use librespot::{
        core::SpotifyUri,
        metadata::{Album as SessionAlbum, Metadata as _},
    };

    wait_until_ready(session).await?;
    let uri =
        SpotifyUri::from_uri(&format!("spotify:album:{source_id}")).context("invalid album id")?;
    let album = SessionAlbum::get(session, &uri)
        .await
        .map_err(|error| anyhow!("the playback session could not read this album: {error}"))?;
    let uris: Vec<String> = album.tracks().filter_map(|uri| uri.to_uri().ok()).collect();
    let tracks: Vec<_> = session_tracks(session, &uris)
        .await?
        .into_iter()
        .filter(crate::model::Track::is_displayable)
        .collect();
    let mut model = model_album(&album).ok_or_else(|| anyhow!("album details were incomplete"))?;
    model.track_count = u32::try_from(tracks.len()).ok();
    Ok((model, tracks))
}

/// The newest releases fetched per kind when an artist page is read through
/// the session; the session lists albums by id only.
/// Releases read per kind (albums, singles, compilations). Three kinds of this
/// many fit in one metadata request.
const SESSION_ARTIST_RELEASES: usize = 50;

/// An artist page through the playback session, for when the Web API is
/// rate limited: profile, popular songs and releases in three requests.
///
/// The last value says whether every release came with it. An artist with
/// more than [`SESSION_ARTIST_RELEASES`] of a kind has a longer discography
/// than one read holds, and the caller may want to page through the Web API.
pub(crate) async fn session_artist(
    session: &Session,
    source_id: &str,
) -> Result<(
    crate::model::Artist,
    Vec<crate::model::Track>,
    crate::model::ArtistAlbumPage,
    bool,
)> {
    use librespot::{
        core::SpotifyUri,
        metadata::{Artist as SessionArtist, Metadata as _},
    };

    wait_until_ready(session).await?;
    let uri = SpotifyUri::from_uri(&format!("spotify:artist:{source_id}"))
        .context("invalid artist id")?;
    let artist = SessionArtist::get(session, &uri)
        .await
        .map_err(|error| anyhow!("the playback session could not read this artist: {error}"))?;
    let popular: Vec<String> = artist
        .top_tracks
        .for_country(&session.country())
        .iter()
        .filter_map(|uri| uri.to_uri().ok())
        .filter(|uri| uri.starts_with("spotify:track:"))
        .take(10)
        .collect();
    let complete = artist.albums_current().count() <= SESSION_ARTIST_RELEASES
        && artist.singles_current().count() <= SESSION_ARTIST_RELEASES
        && artist.compilations_current().count() <= SESSION_ARTIST_RELEASES;
    let releases: Vec<String> = artist
        .albums_current()
        .take(SESSION_ARTIST_RELEASES)
        .chain(artist.singles_current().take(SESSION_ARTIST_RELEASES))
        .chain(artist.compilations_current().take(SESSION_ARTIST_RELEASES))
        .filter_map(|uri| uri.to_uri().ok())
        .collect();
    let (tracks, mut albums) = futures::future::try_join(
        session_tracks(session, &popular),
        session_albums(session, &releases),
    )
    .await?;
    // Newest first, as the artist page lists them.
    albums.sort_by(|a, b| b.release_date.cmp(&a.release_date));
    let name = artist.name.clone();
    let artwork_url = cover_url(&artist.portraits)
        .or_else(|| cover_url(&artist.portrait_group))
        .or_else(|| albums.iter().find_map(|album| album.artwork_url.clone()));
    let picture_url =
        largest_cover_url(&artist.portraits).or_else(|| largest_cover_url(&artist.portrait_group));
    let total = u32::try_from(albums.len()).unwrap_or(u32::MAX);
    Ok((
        crate::model::Artist {
            picture_url,
            provider: crate::model::Provider::Spotify,
            source_id: source_id.to_owned(),
            spotify_uri: Some(format!("spotify:artist:{source_id}")),
            name: name.into(),
            artwork_url,
            genres: Vec::new(),
        },
        tracks,
        crate::model::ArtistAlbumPage {
            albums,
            next_offset: None,
            total,
        },
        complete,
    ))
}

/// Releases fetched per kind (albums, singles) for each artist when scanning
/// for new music; the session lists a catalogue newest first.
const SESSION_NEW_PER_KIND: usize = 4;
/// Albums asked for in one metadata request. Spotify answered 150 at once in
/// about 120 ms; the Home feed asks for at most 18 artists x 8 albums = 144.
const SESSION_ALBUM_BATCH: usize = 150;

/// Recent releases from `artist_ids` through the playback session, newest
/// first, for the Home feed: one request for all the artists and a few for
/// their albums, where the Web API needs one request per artist. `cutoff` is
/// the oldest release date (`YYYY-MM-DD`) worth showing.
pub(crate) async fn session_new_releases(
    session: &Session,
    artist_ids: &[String],
    cutoff: &str,
) -> Result<Vec<crate::model::Album>> {
    use librespot::{metadata::Artist as SessionArtist, protocol::extension_kind::ExtensionKind};
    use protobuf::Message as _;

    wait_until_ready(session).await?;
    let artist_uris: Vec<String> = artist_ids
        .iter()
        .map(|id| format!("spotify:artist:{id}"))
        .collect();
    let answers = extended_metadata(session, &artist_uris, ExtensionKind::ARTIST_V4).await?;
    if answers.is_empty() {
        bail!("the playback session knew none of these artists");
    }
    let mut album_uris: Vec<String> = Vec::new();
    for (_, bytes) in answers {
        let Ok(message) = librespot::protocol::metadata::Artist::parse_from_bytes(&bytes) else {
            continue;
        };
        let Ok(artist) = SessionArtist::try_from(&message) else {
            continue;
        };
        album_uris.extend(
            artist
                .albums_current()
                .take(SESSION_NEW_PER_KIND)
                .chain(artist.singles_current().take(SESSION_NEW_PER_KIND))
                .filter_map(|uri| uri.to_uri().ok()),
        );
    }
    album_uris.sort();
    album_uris.dedup();
    let batches = futures::future::try_join_all(
        album_uris
            .chunks(SESSION_ALBUM_BATCH)
            .map(|chunk| session_albums(session, chunk)),
    )
    .await?;
    let mut albums: Vec<crate::model::Album> = batches
        .into_iter()
        .flatten()
        .filter(|album| {
            album
                .release_date
                .as_deref()
                .is_some_and(|date| date >= cutoff)
        })
        .collect();
    albums.sort_by(|a, b| {
        b.release_date
            .cmp(&a.release_date)
            .then_with(|| a.name.cmp(&b.name))
    });
    albums.truncate(crate::model::NEW_RELEASE_LIMIT);
    Ok(albums)
}

/// The widest of a picture's sizes, for the head of an artist's page.
fn largest_cover_url(covers: &librespot::metadata::image::Images) -> Option<String> {
    covers
        .iter()
        .max_by_key(|image| image.width)
        .map(|image| format!("https://i.scdn.co/image/{}", image.id))
}

/// A cover close to 300 pixels wide, as the Web API path picks.
fn cover_url(covers: &librespot::metadata::image::Images) -> Option<String> {
    covers
        .iter()
        .filter(|image| image.width >= 300)
        .min_by_key(|image| image.width)
        .or_else(|| covers.iter().max_by_key(|image| image.width))
        .map(|image| format!("https://i.scdn.co/image/{}", image.id))
}

fn model_album(album: &librespot::metadata::Album) -> Option<crate::model::Album> {
    let date = album.date.0;
    Some(crate::model::Album {
        provider: crate::model::Provider::Spotify,
        source_id: album.id.to_id().ok()?,
        spotify_uri: album.id.to_uri().ok(),
        name: album.name.clone().into(),
        artists: album
            .artists
            .iter()
            .map(|artist| crate::model::ArtistRef {
                name: artist.name.clone().into(),
                source_id: artist.id.to_id().ok(),
                spotify_uri: artist.id.to_uri().ok(),
            })
            .collect(),
        release_date: Some(format!(
            "{:04}-{:02}-{:02}",
            date.year(),
            u8::from(date.month()),
            date.day()
        )),
        artwork_url: cover_url(&album.covers),
        track_count: None,
    })
}

fn model_track(track: &librespot::metadata::Track) -> Option<crate::model::Track> {
    use crate::model::{AlbumRef, ArtistRef, Provider, Track};

    let source_id = track.id.to_id().ok()?;
    let artists: Vec<ArtistRef> = track
        .artists
        .iter()
        .map(|artist| ArtistRef {
            name: artist.name.clone().into(),
            source_id: artist.id.to_id().ok(),
            spotify_uri: artist.id.to_uri().ok(),
        })
        .collect();
    let cover = cover_url(&track.album.covers);
    let album_id = track.album.id.to_id().ok();
    let album = AlbumRef {
        name: track.album.name.clone().into(),
        spotify_uri: track.album.id.to_uri().ok(),
        source_id: album_id,
        artwork_url: cover.clone(),
    };
    Some(Track {
        provider: Provider::Spotify,
        spotify_uri: track.id.to_uri().ok(),
        source_id,
        isrc: None,
        title: track.name.clone().into(),
        artist: artists
            .iter()
            .map(|artist| artist.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
            .into(),
        artists,
        album: album.name.clone(),
        album_ref: Some(album),
        duration_ms: u32::try_from(track.duration).ok()?,
        artwork_url: cover,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(uri: &str, name: &str) -> Value {
        json!({"content": {"data": {
            "__typename": "Playlist",
            "uri": uri,
            "name": name,
            "description": "<a href=\"x\">glaive</a>, Ericdoa &amp; more",
            "images": {"items": [{"sources": [
                {"url": "https://i.scdn.co/small", "width": 64},
                {"url": "https://i.scdn.co/large", "width": 640},
                {"url": "http://insecure", "width": 9999}
            ]}]},
            "ownerV2": {"data": {"name": "Spotify"}}
        }}})
    }

    fn page(items: Vec<Value>, total: usize) -> Value {
        json!({"data": {"homeSections": {"sections": [
            {"sectionItems": {"items": items, "totalCount": total}}
        ]}}})
    }

    const ONE: &str = "spotify:playlist:37i9dQZF1E39Q6ggt8iyvY";
    const TWO: &str = "spotify:playlist:37i9dQZF1E3aaaaaaaaaaa";

    #[test]
    fn a_card_becomes_a_mix_with_the_widest_secure_cover() {
        let parsed = parse_page(&page(vec![card(ONE, "Daily Mix 1")], 1)).unwrap();
        let mix = &parsed.mixes[0];
        assert_eq!(mix.playlist.source_id, "37i9dQZF1E39Q6ggt8iyvY");
        assert_eq!(mix.playlist.name.as_ref(), "Daily Mix 1");
        assert_eq!(
            mix.playlist.artwork_url.as_deref(),
            Some("https://i.scdn.co/large")
        );
        assert_eq!(mix.description.as_deref(), Some("glaive, Ericdoa & more"));
    }

    #[test]
    fn other_card_types_the_dj_and_bad_ids_are_skipped_but_counted() {
        let mut album = card(ONE, "An album");
        album["content"]["data"]["__typename"] = json!("Album");
        let items = vec![
            album,
            card(DJ_URI, "DJ"),
            card("spotify:playlist:short", "Bad"),
            card(TWO, "Kept"),
        ];
        let parsed = parse_page(&page(items, 4)).unwrap();
        assert_eq!(parsed.mixes.len(), 1);
        assert_eq!(parsed.count, 4);
        assert!(!parsed.more(0));
    }

    #[test]
    fn paging_follows_the_total_not_the_cards_kept() {
        let parsed = parse_page(&page(vec![card(ONE, "One")], 45)).unwrap();
        assert!(parsed.more(0));
        assert!(!parsed.more(44));
    }

    #[test]
    fn an_empty_or_errored_answer_is_a_failure() {
        assert!(parse_page(&json!({"data": {"homeSections": {"sections": []}}})).is_err());
        assert!(parse_page(&json!({"errors": [{"message": "no"}]})).is_err());
        assert!(parse_page(&json!({})).is_err());
    }
}

#[cfg(test)]
mod session_probe {
    /// Reads an album and an artist through the playback session with the
    /// credentials Sonder stored on this machine. Run by hand:
    /// `cargo test made_for_you::session_probe -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a signed-in Sonder on this machine and the network"]
    fn album_and_artist() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let playback = crate::playback::BuiltIn::reconnect().await.unwrap();
            let session = playback.session_for_probe();
            // Abbey Road and The Beatles.
            let (album, tracks) = super::session_album(session, "0ETFjACtuP2ADo6LFhL6HN")
                .await
                .unwrap();
            println!(
                "{} {:?} {:?} {} tracks",
                album.name,
                album.release_date,
                album.artwork_url,
                tracks.len()
            );
            for track in tracks.iter().take(3) {
                println!(
                    "  {} - {} {}ms",
                    track.title, track.artist, track.duration_ms
                );
            }
            let (artist, popular, page, _) =
                super::session_artist(session, "3WrFJ7ztbogyGnTHbHJFl2")
                    .await
                    .unwrap();
            println!(
                "{} {:?} popular {} albums {}",
                artist.name,
                artist.artwork_url,
                popular.len(),
                page.albums.len()
            );
            for album in page.albums.iter().take(5) {
                println!("  {} {:?}", album.name, album.release_date);
            }
        });
    }

    /// New releases for a handful of artists in a few requests, newest first.
    #[test]
    #[ignore = "needs a signed-in Sonder on this machine and the network"]
    fn new_releases() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let playback = crate::playback::BuiltIn::reconnect().await.unwrap();
            let session = playback.session_for_probe();
            // The Beatles, Taylor Swift, Kendrick Lamar, Drake.
            let ids = [
                "3WrFJ7ztbogyGnTHbHJFl2",
                "06HL4z0CvFAxyc27GXpf02",
                "2YZyLoL8N0Wb9xBt1NhZWg",
                "3TVXtAsR1Inumwj472S9r4",
            ]
            .map(str::to_owned);
            let started = std::time::Instant::now();
            let albums = super::session_new_releases(session, &ids, "2025-01-01")
                .await
                .unwrap();
            println!("{} albums in {:?}", albums.len(), started.elapsed());
            for album in albums.iter().take(8) {
                println!(
                    "  {} - {} {:?}",
                    album.name,
                    album
                        .artists
                        .first()
                        .map_or("", |artist| artist.name.as_str()),
                    album.release_date
                );
            }
        });
    }
}
