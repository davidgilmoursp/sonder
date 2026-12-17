//! Tells Spotify what Sonder is playing.
//!
//! Sonder streams with librespot's player but is not a Spotify Connect device,
//! so Spotify's servers never learn that anything is playing. Everything that
//! reads "what is this account listening to" (Discord's Spotify connection,
//! friends' activity, the Spotify apps' device picker) then sees nothing.
//!
//! This registers the session as a device and sends it the song, its position
//! and whether it plays, as Spotify's own apps do. It only reports: Sonder
//! never takes commands from other Spotify apps, so anything sent to it is
//! refused. Every failure here is logged and ignored, because playback never
//! depends on it.
use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, anyhow};
use futures::StreamExt as _;
use librespot::{
    core::{
        dealer::{manager::BoxedStreamResult, protocol::Message},
        session::Session,
    },
    protocol::{
        connect::{Capabilities, Device, DeviceInfo, MemberType, PutStateReason, PutStateRequest},
        devices::DeviceType,
        player::{
            ContextPlayerOptions, PlayOrigin, PlayerState, ProvidedTrack, Restrictions,
            Suppressions,
        },
    },
};
use protobuf::{EnumOrUnknown, MessageField};
use tokio::sync::watch;

use crate::model::{Repeat, Track};

/// How long to wait for Spotify to hand the new device its connection id.
const CONNECTION_WAIT: Duration = Duration::from_secs(30);
/// Maximum time to wait for Spotify to acknowledge device removal on shutdown.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(2);
/// A position this far from where the last report said it would be is a seek.
const SEEK_TOLERANCE_MS: u32 = 2_000;

/// What is playing, as Spotify is told.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Report {
    pub uri: String,
    pub duration_ms: u32,
    pub position_ms: u32,
    pub playing: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// Where the song came from, which Spotify's own apps always say.
    pub album_uri: Option<String>,
    pub artist_uri: Option<String>,
}

/// Decides when the player's state is worth sending: when the song changes,
/// playback starts or stops, options change, or the position jumps. Ordinary
/// ticking along is not, because Spotify works the position out from the last
/// report.
#[derive(Default)]
pub(crate) struct Reporter {
    last: Option<(Report, Instant)>,
}

impl Reporter {
    /// `Some(report)` is a state to send; `Some(None)` says playback ended;
    /// `None` says nothing changed.
    pub(crate) fn next(
        &mut self,
        track: Option<&Track>,
        playing: bool,
        position_ms: u32,
        shuffle: bool,
        repeat: Repeat,
        now: Instant,
    ) -> Option<Option<Report>> {
        let report = track.and_then(|track| {
            let uri = track.spotify_uri.clone()?;
            Some(Report {
                uri,
                duration_ms: track.duration_ms,
                position_ms: position_ms.min(track.duration_ms),
                playing,
                shuffle,
                repeat,
                album_uri: track
                    .album_ref
                    .as_ref()
                    .and_then(|album| album.spotify_uri.clone()),
                artist_uri: track
                    .artists
                    .first()
                    .and_then(|artist| artist.spotify_uri.clone()),
            })
        });
        let Some(report) = report else {
            return self.last.take().map(|_| None);
        };
        // A paused snapshot loaded at startup has never played on this device,
        // so it must not claim the account's active Spotify Connect slot.
        if self.last.is_none() && !report.playing {
            return None;
        }
        if let Some((previous, at)) = &self.last {
            let expected = if previous.playing {
                let elapsed = now.saturating_duration_since(*at).as_millis();
                previous
                    .position_ms
                    .saturating_add(u32::try_from(elapsed).unwrap_or(u32::MAX))
            } else {
                previous.position_ms
            };
            if previous.uri == report.uri
                && previous.playing == report.playing
                && previous.shuffle == report.shuffle
                && previous.repeat == report.repeat
                && report.position_ms.abs_diff(expected) < SEEK_TOLERANCE_MS
            {
                return None;
            }
        }
        self.last = Some((report.clone(), now));
        Some(Some(report))
    }
}

/// The registered device. Dropping it ends the task, which tells Spotify the
/// device is no longer playing.
pub(crate) struct ConnectPresence {
    session_id: String,
    sender: watch::Sender<Option<Report>>,
    task: tokio::task::JoinHandle<()>,
}

impl ConnectPresence {
    /// Registers for the messages Spotify sends a new device, then connects the
    /// push channel and announces the device from a task.
    pub(crate) fn start(session: Session) -> Result<Self> {
        let connection_ids = session
            .dealer()
            .listen_for("hm://pusher/v1/connections/", |message: Message| {
                message
                    .headers
                    .get("Spotify-Connection-Id")
                    .cloned()
                    .ok_or_else(|| librespot::core::Error::not_found("no connection id"))
            })
            .map_err(|error| anyhow!("could not listen for Spotify's push channel: {error}"))?;
        let (sender, reports) = watch::channel(None);
        let session_id = session.session_id();
        let task = tokio::spawn(run(session, connection_ids, reports));
        Ok(Self {
            session_id,
            sender,
            task,
        })
    }

    /// Whether this was started for `session`, and so is still the right one.
    pub(crate) fn is_for(&self, session: &Session) -> bool {
        self.session_id == session.session_id()
    }

    pub(crate) fn report(&self, report: Option<Report>) {
        self.sender.send_replace(report);
    }

    /// Marks the device inactive and deletes it from Spotify before playback
    /// disconnects, bounded so app shutdown cannot hang.
    pub(crate) async fn shutdown(self) {
        let Self { sender, task, .. } = self;
        drop(sender);
        let _ = tokio::time::timeout(SHUTDOWN_WAIT, task).await;
    }
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(i64::MAX)
}

/// What Spotify keeps for this device.
struct State {
    device_id: String,
    request: PutStateRequest,
    started_at: Option<i64>,
}

impl State {
    fn new(session: &Session) -> Self {
        Self::from_parts(
            session.device_id().to_owned(),
            session.client_id(),
            session.session_id(),
        )
    }

    fn from_parts(device_id: String, client_id: String, session_id: String) -> Self {
        let device_info = DeviceInfo {
            can_play: true,
            volume: u32::from(u16::MAX),
            name: "Sonder".to_owned(),
            device_id: device_id.clone(),
            device_type: EnumOrUnknown::new(DeviceType::COMPUTER),
            device_software_version: env!("CARGO_PKG_VERSION").to_owned(),
            spirc_version: "3.2.6".to_owned(),
            client_id,
            capabilities: MessageField::some(Capabilities {
                can_be_player: true,
                gaia_eq_connect_id: true,
                is_observable: true,
                // Spotify marks `is_controllable: false` devices restricted,
                // which Discord's device lookup skips. Command/transfer flags
                // stay false because Sonder does not accept remote commands.
                is_controllable: true,
                volume_steps: 64,
                supports_command_request: false,
                supports_transfer_command: false,
                supports_set_options_command: false,
                disable_volume: true,
                needs_full_player_state: true,
                supports_gzip_pushes: true,
                supported_types: vec![
                    "audio/track".to_owned(),
                    "audio/local".to_owned(),
                    "audio/episode".to_owned(),
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        Self {
            device_id,
            request: PutStateRequest {
                member_type: EnumOrUnknown::new(MemberType::CONNECT_STATE),
                put_state_reason: EnumOrUnknown::new(PutStateReason::NEW_DEVICE),
                device: MessageField::some(Device {
                    device_info: MessageField::some(device_info),
                    player_state: MessageField::some(PlayerState {
                        session_id,
                        is_system_initiated: true,
                        playback_speed: 1.,
                        play_origin: MessageField::some(PlayOrigin::new()),
                        suppressions: MessageField::some(Suppressions::new()),
                        options: MessageField::some(ContextPlayerOptions::new()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
                ..Default::default()
            },
            started_at: None,
        }
    }

    fn apply(&mut self, report: &Report) {
        self.apply_at(report, now_ms());
    }

    fn apply_at(&mut self, report: &Report, now: i64) {
        let started = *self.started_at.get_or_insert(now);
        let player = self
            .request
            .device
            .as_mut()
            .and_then(|device| device.player_state.as_mut())
            .expect("the player state is always there");
        if player.track.uri != report.uri || player.playback_id.is_empty() {
            // A new song starts a new playback, as it does in Spotify's apps.
            player.playback_id = format!("{:032x}", u128::try_from(now).unwrap_or_default());
            player.queue_revision = format!("{now}");
        }
        // The listener chose this, as far as Spotify can tell: Spotify's apps
        // say so for every click, and anything reading the account's listening
        // treats a song the player moved to by itself as less certain.
        player.is_system_initiated = false;
        let context = report.album_uri.clone().unwrap_or_default();
        player.context_uri = context.clone();
        player.context_url = if context.is_empty() {
            String::new()
        } else {
            format!("context://{context}")
        };
        player.play_origin = MessageField::some(PlayOrigin {
            feature_identifier: if context.is_empty() {
                "your_library".to_owned()
            } else {
                "album".to_owned()
            },
            feature_version: format!("sonder-{}", env!("CARGO_PKG_VERSION")),
            referrer_identifier: "your_library".to_owned(),
            device_identifier: self.device_id.clone(),
            ..Default::default()
        });
        // Spotify Desktop leaves `position` at 0 and puts the live offset in
        // `position_as_of_timestamp` (plus `track.metadata["position"]`).
        player.position = 0;
        player.timestamp = now;
        player.position_as_of_timestamp = i64::from(report.position_ms);
        player.duration = i64::from(report.duration_ms);
        // In Spotify Connect, `is_playing` means a playback session is active
        // on this device; active playback is `is_playing && !is_paused`.
        // Spotify Desktop sends `is_playing = true, is_paused = true` on pause.
        player.is_playing = true;
        player.is_paused = !report.playing;
        player.is_buffering = false;
        player.playback_speed = if report.playing { 1. } else { 0. };
        player.options = MessageField::some(ContextPlayerOptions {
            shuffling_context: report.shuffle,
            repeating_context: report.repeat == Repeat::All,
            repeating_track: report.repeat == Repeat::One,
            playback_speed: Some(1.0),
            modes: [
                ("context_enhancement".to_owned(), "NONE".to_owned()),
                ("jam".to_owned(), "off".to_owned()),
            ]
            .into(),
            ..Default::default()
        });
        player.restrictions = MessageField::some(Restrictions {
            disallow_pausing_reasons: if report.playing {
                Vec::new()
            } else {
                vec!["already_paused".to_owned()]
            },
            disallow_resuming_reasons: if report.playing {
                vec!["not_paused".to_owned()]
            } else {
                Vec::new()
            },
            disallow_setting_playback_speed_reasons: vec![
                "not_supported_by_content_type".to_owned(),
            ],
            ..Default::default()
        });
        let mut metadata = HashMap::from([
            ("duration".to_owned(), report.duration_ms.to_string()),
            ("position".to_owned(), report.position_ms.to_string()),
            ("playback_speed".to_owned(), "1.000000".to_owned()),
            ("media.type".to_owned(), "audio".to_owned()),
            ("track_player".to_owned(), "audio".to_owned()),
            ("provider".to_owned(), "context".to_owned()),
            ("requested_uri".to_owned(), report.uri.clone()),
            ("entity_uri".to_owned(), report.uri.clone()),
            ("is_queued".to_owned(), "false".to_owned()),
        ]);
        if !context.is_empty() {
            metadata.insert("context_uri".to_owned(), context.clone());
        }
        player.track = MessageField::some(ProvidedTrack {
            uri: report.uri.clone(),
            uid: report.uri.rsplit(':').next().unwrap_or_default().to_owned(),
            provider: "context".to_owned(),
            album_uri: context,
            artist_uri: report.artist_uri.clone().unwrap_or_default(),
            metadata,
            ..Default::default()
        });
        self.request.is_active = true;
        self.request.started_playing_at = u64::try_from(started).unwrap_or_default();
        self.request.has_been_playing_for_ms = u64::try_from(now - started).unwrap_or_default();
        self.request.client_side_timestamp = u64::try_from(now).unwrap_or_default();
    }

    /// Advances timestamps and playing position before re-announcing on a fresh
    /// dealer connection so Spotify does not jump back to an old timestamp.
    fn refresh_timestamps(&mut self, now: i64) {
        self.request.client_side_timestamp = u64::try_from(now).unwrap_or_default();
        if !self.request.is_active {
            return;
        }
        if let Some(started) = self.started_at {
            self.request.has_been_playing_for_ms =
                u64::try_from(now.saturating_sub(started)).unwrap_or_default();
        }
        if let Some(player) = self
            .request
            .device
            .as_mut()
            .and_then(|device| device.player_state.as_mut())
        {
            if player.is_playing && !player.is_paused && player.timestamp > 0 {
                let elapsed = now.saturating_sub(player.timestamp).max(0);
                let advanced = player
                    .position_as_of_timestamp
                    .saturating_add(elapsed)
                    .min(player.duration);
                player.position_as_of_timestamp = advanced;
                if let Some(track) = player.track.as_mut() {
                    track
                        .metadata
                        .insert("position".to_owned(), advanced.to_string());
                }
            }
            player.timestamp = now;
        }
    }

    async fn send(&mut self, session: &Session, reason: PutStateReason) {
        self.request.put_state_reason = EnumOrUnknown::new(reason);
        if let Err(error) = session
            .spclient()
            .put_connect_state_request(&self.request)
            .await
        {
            log::warn!("connect state: Spotify refused the playback report: {error}");
        }
    }

    async fn inactive(&mut self, session: &Session) {
        self.request.is_active = false;
        self.started_at = None;
        if let Some(player) = self
            .request
            .device
            .as_mut()
            .and_then(|device| device.player_state.as_mut())
        {
            player.is_playing = false;
            player.is_paused = false;
        }
        // `notify = true` tells Spotify to broadcast the idle state to other
        // devices and player-notification listeners (including Discord).
        if let Err(error) = session.spclient().put_connect_state_inactive(true).await {
            log::debug!("connect state: could not mark the device idle: {error}");
        }
    }

    async fn delete(&mut self, session: &Session) {
        self.inactive(session).await;
        if let Err(error) = session.spclient().delete_connect_state_request().await {
            log::debug!("connect state: could not remove the device: {error}");
        }
    }
}

async fn run(
    session: Session,
    mut connection_ids: BoxedStreamResult<String>,
    mut reports: watch::Receiver<Option<Report>>,
) {
    if let Err(error) = session.dealer().start().await {
        log::warn!("connect state: could not open Spotify's push channel: {error}");
        return;
    }
    let first = tokio::time::timeout(CONNECTION_WAIT, connection_ids.next()).await;
    let Ok(Some(Ok(connection_id))) = first else {
        log::warn!("connect state: Spotify sent no connection id");
        return;
    };
    session.set_connection_id(&connection_id);
    let mut state = State::new(&session);
    state.send(&session, PutStateReason::NEW_DEVICE).await;
    log::info!("connect state: registered as a Spotify device");
    // Whatever was reported while connecting is sent first.
    reports.mark_changed();
    loop {
        tokio::select! {
            changed = reports.changed() => {
                if changed.is_err() {
                    state.delete(&session).await;
                    return;
                }
                let report = reports.borrow_and_update().clone();
                match report {
                    Some(report) => {
                        state.apply(&report);
                        state.send(&session, PutStateReason::PLAYER_STATE_CHANGED).await;
                    }
                    None => state.inactive(&session).await,
                }
            }
            id = connection_ids.next() => {
                // The push channel reconnected: the device must be announced again.
                let Some(Ok(id)) = id else { return };
                session.set_connection_id(&id);
                state.refresh_timestamps(now_ms());
                state.send(&session, PutStateReason::NEW_CONNECTION).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Provider, Track};

    fn track(uri: Option<&str>, provider: Provider) -> Track {
        Track {
            provider,
            source_id: "id".to_owned(),
            spotify_uri: uri.map(str::to_owned),
            isrc: None,
            title: "Song".into(),
            artist: "Artist".into(),
            artists: Vec::new(),
            album: "Album".into(),
            album_ref: None,
            duration_ms: 200_000,
            artwork_url: None,
        }
    }

    fn spotify(uri: &str) -> Track {
        track(Some(uri), Provider::Spotify)
    }

    fn sample_report(uri: &str, playing: bool, position_ms: u32) -> Report {
        Report {
            uri: uri.to_owned(),
            duration_ms: 200_000,
            position_ms,
            playing,
            shuffle: false,
            repeat: Repeat::Off,
            album_uri: Some("spotify:album:x".to_owned()),
            artist_uri: Some("spotify:artist:y".to_owned()),
        }
    }

    /// Registers this machine's session as a device, says a song is playing,
    /// and reads back the account's device list that Spotify answers with.
    #[test]
    #[ignore = "needs a signed-in Sonder on this machine and the network; briefly takes over playback"]
    fn probe_presence() {
        use protobuf::Message as _;
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let playback = crate::playback::BuiltIn::reconnect().await.unwrap();
            let session = playback.session_for_probe().clone();
            crate::made_for_you::wait_until_ready(&session)
                .await
                .unwrap();
            let mut ids = session
                .dealer()
                .listen_for("hm://pusher/v1/connections/", |message: Message| {
                    message
                        .headers
                        .get("Spotify-Connection-Id")
                        .cloned()
                        .ok_or_else(|| librespot::core::Error::not_found("no id"))
                })
                .unwrap();
            session.dealer().start().await.unwrap();
            let id = ids.next().await.unwrap().unwrap();
            session.set_connection_id(&id);
            let mut state = State::new(&session);
            state.apply(&Report {
                uri: "spotify:track:4uLU6hMCjMI75M1A2tKUQC".into(),
                duration_ms: 213_573,
                position_ms: 30_000,
                playing: true,
                shuffle: false,
                repeat: Repeat::Off,
                album_uri: Some("spotify:album:4xhsdVLg3DGSzUXVHYlO8p".into()),
                artist_uri: Some("spotify:artist:0gxyHStUsqpMadRV0Di1Qt".into()),
            });
            for (step, reason) in [
                PutStateReason::NEW_DEVICE,
                PutStateReason::PLAYER_STATE_CHANGED,
                PutStateReason::PLAYER_STATE_CHANGED,
                PutStateReason::PLAYER_STATE_CHANGED,
            ]
            .into_iter()
            .enumerate()
            {
                if step == 3 {
                    // A file from Local Files.
                    state.apply(&Report {
                        uri: crate::local_files::local_uri("Ana Lind", "Rooms", "Harbour", 200_000),
                        duration_ms: 200_000,
                        position_ms: 0,
                        playing: true,
                        shuffle: false,
                        repeat: Repeat::Off,
                        album_uri: None,
                        artist_uri: None,
                    });
                }
                if step == 2 {
                    // The next song, as the player reports it.
                    state.apply(&Report {
                        uri: "spotify:track:7ouMYWpwJ422jRcDASZB7P".into(),
                        duration_ms: 200_000,
                        position_ms: 0,
                        playing: true,
                        shuffle: false,
                        repeat: Repeat::Off,
                        album_uri: None,
                        artist_uri: None,
                    });
                }
                state.request.put_state_reason = EnumOrUnknown::new(reason);
                let answer = session
                    .spclient()
                    .put_connect_state_request(&state.request)
                    .await;
                match answer {
                    Ok(bytes) => {
                        let cluster =
                            librespot::protocol::connect::Cluster::parse_from_bytes(&bytes)
                                .unwrap();
                        println!(
                            "{reason:?}: ours={} active={} track={} playing={} paused={} devices={:?}",
                            session.device_id(),
                            cluster.active_device_id,
                            cluster.player_state.track.uri,
                            cluster.player_state.is_playing,
                            cluster.player_state.is_paused,
                            cluster
                                .device
                                .iter()
                                .map(|(id, device)| (id.clone(), device.name.clone()))
                                .collect::<Vec<_>>()
                        );
                    }
                    Err(error) => println!("{reason:?}: refused: {error}"),
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            state.delete(&session).await;
        });
    }

    #[test]
    fn a_new_song_and_a_pause_are_sent_but_playing_on_is_not() {
        let mut reporter = Reporter::default();
        let start = Instant::now();
        let song = spotify("spotify:track:a");
        assert!(
            reporter
                .next(Some(&song), true, 0, false, Repeat::Off, start)
                .is_some()
        );
        // Four seconds of ordinary playback say nothing new.
        let later = start + Duration::from_secs(4);
        assert_eq!(
            reporter.next(Some(&song), true, 4_100, false, Repeat::Off, later),
            None
        );
        let paused = reporter
            .next(Some(&song), false, 4_200, false, Repeat::Off, later)
            .expect("a pause is news")
            .expect("still a song");
        assert!(!paused.playing);
        assert_eq!(paused.position_ms, 4_200);
        // A pause stays still, so the clock does not move the expected position.
        let much_later = later + Duration::from_secs(60);
        assert_eq!(
            reporter.next(Some(&song), false, 4_200, false, Repeat::Off, much_later),
            None
        );
    }

    #[test]
    fn an_initial_paused_snapshot_does_not_claim_the_active_device() {
        let mut reporter = Reporter::default();
        let start = Instant::now();
        let song = spotify("spotify:track:a");
        assert_eq!(
            reporter.next(Some(&song), false, 42_000, false, Repeat::Off, start),
            None
        );
        // Once playback starts, both playing and a later pause are reported.
        assert!(
            reporter
                .next(Some(&song), true, 42_000, false, Repeat::Off, start)
                .is_some()
        );
        assert!(
            reporter
                .next(
                    Some(&song),
                    false,
                    44_000,
                    false,
                    Repeat::Off,
                    start + Duration::from_secs(2)
                )
                .is_some()
        );
    }

    #[test]
    fn a_seek_or_a_different_song_or_option_change_is_sent() {
        let mut reporter = Reporter::default();
        let start = Instant::now();
        let song = spotify("spotify:track:a");
        reporter.next(Some(&song), true, 0, false, Repeat::Off, start);
        let jumped = reporter
            .next(
                Some(&song),
                true,
                90_000,
                false,
                Repeat::Off,
                start + Duration::from_secs(1),
            )
            .expect("a seek is news")
            .expect("still a song");
        assert_eq!(jumped.position_ms, 90_000);
        let shuffled = reporter
            .next(
                Some(&song),
                true,
                90_500,
                true,
                Repeat::Off,
                start + Duration::from_millis(1_500),
            )
            .expect("toggling shuffle is news")
            .expect("still a song");
        assert!(shuffled.shuffle);
        let other = spotify("spotify:track:b");
        let changed = reporter
            .next(
                Some(&other),
                true,
                0,
                true,
                Repeat::One,
                start + Duration::from_secs(2),
            )
            .expect("a new song is news")
            .expect("a song");
        assert_eq!(changed.uri, "spotify:track:b");
        assert_eq!(changed.repeat, Repeat::One);
    }

    #[test]
    fn stopping_is_said_once_and_a_song_with_no_address_is_not_reported() {
        let mut reporter = Reporter::default();
        let start = Instant::now();
        let song = spotify("spotify:track:a");
        reporter.next(Some(&song), true, 0, false, Repeat::Off, start);
        assert_eq!(
            reporter.next(None, false, 0, false, Repeat::Off, start),
            Some(None)
        );
        assert_eq!(
            reporter.next(None, false, 0, false, Repeat::Off, start),
            None
        );
        // A song without a Spotify address has nothing to say.
        let nameless = track(None, Provider::Spotify);
        assert_eq!(
            reporter.next(Some(&nameless), true, 0, false, Repeat::Off, start),
            None
        );
    }

    #[test]
    fn the_position_never_passes_the_end() {
        let mut reporter = Reporter::default();
        let song = spotify("spotify:track:a");
        let report = reporter
            .next(
                Some(&song),
                true,
                999_999,
                false,
                Repeat::Off,
                Instant::now(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(report.position_ms, 200_000);
    }

    #[test]
    fn a_report_carries_where_the_song_came_from() {
        let mut song = spotify("spotify:track:a");
        song.album_ref = Some(crate::model::AlbumRef {
            spotify_uri: Some("spotify:album:x".into()),
            ..Default::default()
        });
        song.artists = vec![crate::model::ArtistRef {
            name: "Artist".into(),
            source_id: None,
            spotify_uri: Some("spotify:artist:y".into()),
        }];
        let report = Reporter::default()
            .next(Some(&song), true, 0, false, Repeat::Off, Instant::now())
            .unwrap()
            .unwrap();
        assert_eq!(report.album_uri.as_deref(), Some("spotify:album:x"));
        assert_eq!(report.artist_uri.as_deref(), Some("spotify:artist:y"));
    }

    #[test]
    fn pause_and_play_match_spotify_desktop_connect_flags() {
        let mut state = State::from_parts("dev".into(), "client".into(), "sess".into());
        let mut playing = sample_report("spotify:track:a", true, 12_000);
        playing.shuffle = true;
        playing.repeat = Repeat::All;
        state.apply_at(&playing, 1_000);

        let player = state.request.device.player_state.as_ref().unwrap();
        assert!(player.is_playing);
        assert!(!player.is_paused);
        assert!(!player.is_buffering);
        assert_eq!(player.position, 0);
        assert_eq!(player.position_as_of_timestamp, 12_000);
        assert_eq!(player.playback_speed, 1.0);
        assert!(player.options.shuffling_context);
        assert!(player.options.repeating_context);
        assert!(!player.options.repeating_track);
        assert_eq!(
            player.restrictions.disallow_resuming_reasons,
            vec!["not_paused".to_owned()]
        );
        assert!(player.restrictions.disallow_pausing_reasons.is_empty());
        assert_eq!(
            player.track.metadata.get("position").map(String::as_str),
            Some("12000")
        );
        let first_playback_id = player.playback_id.clone();

        // Pausing keeps `is_playing = true` and flips `is_paused = true`,
        // matching Spotify Desktop's PlayerState.
        let paused = sample_report("spotify:track:a", false, 15_000);
        state.apply_at(&paused, 4_000);
        let player = state.request.device.player_state.as_ref().unwrap();
        assert!(player.is_playing);
        assert!(player.is_paused);
        assert!(!player.is_buffering);
        assert_eq!(player.position, 0);
        assert_eq!(player.position_as_of_timestamp, 15_000);
        assert_eq!(player.playback_speed, 0.0);
        assert_eq!(player.playback_id, first_playback_id);
        assert_eq!(
            player.restrictions.disallow_pausing_reasons,
            vec!["already_paused".to_owned()]
        );
        assert!(player.restrictions.disallow_resuming_reasons.is_empty());

        // Switching tracks starts a new playback_id.
        let next = sample_report("spotify:track:b", true, 0);
        state.apply_at(&next, 5_000);
        let player = state.request.device.player_state.as_ref().unwrap();
        assert_ne!(player.playback_id, first_playback_id);
        assert!(player.is_playing);
        assert!(!player.is_paused);
    }

    #[test]
    fn reconnect_refreshes_timestamps_and_advances_playing_position_only() {
        let mut state = State::from_parts("dev".into(), "client".into(), "sess".into());
        state.apply_at(&sample_report("spotify:track:a", true, 10_000), 1_000);
        state.refresh_timestamps(6_000);
        let player = state.request.device.player_state.as_ref().unwrap();
        assert_eq!(player.timestamp, 6_000);
        assert_eq!(player.position_as_of_timestamp, 15_000);
        assert_eq!(state.request.client_side_timestamp, 6_000);
        assert_eq!(
            player.track.metadata.get("position").map(String::as_str),
            Some("15000")
        );

        // When paused, reconnecting updates timestamps without moving position.
        state.apply_at(&sample_report("spotify:track:a", false, 15_000), 7_000);
        state.refresh_timestamps(20_000);
        let player = state.request.device.player_state.as_ref().unwrap();
        assert_eq!(player.timestamp, 20_000);
        assert_eq!(player.position_as_of_timestamp, 15_000);
    }
}
