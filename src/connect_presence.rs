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
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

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
        player::{ContextPlayerOptions, PlayOrigin, PlayerState, ProvidedTrack, Suppressions},
    },
};
use protobuf::{EnumOrUnknown, MessageField};
use tokio::sync::watch;

use crate::model::Track;

/// How long to wait for Spotify to hand the new device its connection id.
const CONNECTION_WAIT: Duration = Duration::from_secs(30);
/// A position this far from where the last report said it would be is a seek.
const SEEK_TOLERANCE_MS: u32 = 2_000;

/// What is playing, as Spotify is told.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Report {
    pub uri: String,
    pub duration_ms: u32,
    pub position_ms: u32,
    pub playing: bool,
}

/// Decides when the player's state is worth sending: when the song changes,
/// playback starts or stops, or the position jumps. Ordinary ticking along is
/// not, because Spotify works the position out from the last report.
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
        now: Instant,
    ) -> Option<Option<Report>> {
        let report = track.filter(|track| !track.is_local()).and_then(|track| {
            let uri = track.spotify_uri.clone()?;
            Some(Report {
                uri,
                duration_ms: track.duration_ms,
                position_ms: position_ms.min(track.duration_ms),
                playing,
            })
        });
        let Some(report) = report else {
            return self.last.take().map(|_| None);
        };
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
        tokio::spawn(run(session, connection_ids, reports));
        Ok(Self { session_id, sender })
    }

    /// Whether this was started for `session`, and so is still the right one.
    pub(crate) fn is_for(&self, session: &Session) -> bool {
        self.session_id == session.session_id()
    }

    pub(crate) fn report(&self, report: Option<Report>) {
        self.sender.send_replace(report);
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
    request: PutStateRequest,
    started_at: Option<i64>,
}

impl State {
    fn new(session: &Session) -> Self {
        let device_info = DeviceInfo {
            can_play: true,
            volume: u32::from(u16::MAX),
            name: "Sonder".to_owned(),
            device_id: session.device_id().to_owned(),
            device_type: EnumOrUnknown::new(DeviceType::COMPUTER),
            device_software_version: env!("CARGO_PKG_VERSION").to_owned(),
            client_id: session.client_id(),
            capabilities: MessageField::some(Capabilities {
                can_be_player: true,
                is_observable: true,
                // Nothing here takes commands from other apps.
                is_controllable: false,
                supports_command_request: false,
                supports_transfer_command: false,
                supports_set_options_command: false,
                disable_volume: true,
                needs_full_player_state: true,
                supports_gzip_pushes: true,
                supported_types: vec!["audio/track".to_owned()],
                ..Default::default()
            }),
            ..Default::default()
        };
        Self {
            request: PutStateRequest {
                member_type: EnumOrUnknown::new(MemberType::CONNECT_STATE),
                put_state_reason: EnumOrUnknown::new(PutStateReason::NEW_DEVICE),
                device: MessageField::some(Device {
                    device_info: MessageField::some(device_info),
                    player_state: MessageField::some(PlayerState {
                        session_id: session.session_id(),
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
        let now = now_ms();
        let started = *self.started_at.get_or_insert(now);
        let player = self
            .request
            .device
            .as_mut()
            .and_then(|device| device.player_state.as_mut())
            .expect("the player state is always there");
        if player.track.uri != report.uri {
            player.playback_id = format!("{:032x}", u128::try_from(now).unwrap_or_default());
        }
        player.timestamp = now;
        player.position_as_of_timestamp = i64::from(report.position_ms);
        player.duration = i64::from(report.duration_ms);
        player.is_playing = report.playing;
        player.is_paused = !report.playing;
        player.is_buffering = false;
        player.playback_speed = if report.playing { 1. } else { 0. };
        player.track = MessageField::some(ProvidedTrack {
            uri: report.uri.clone(),
            provider: "context".to_owned(),
            ..Default::default()
        });
        self.request.is_active = true;
        self.request.started_playing_at = u64::try_from(started).unwrap_or_default();
        self.request.has_been_playing_for_ms = u64::try_from(now - started).unwrap_or_default();
        self.request.client_side_timestamp = u64::try_from(now).unwrap_or_default();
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
        if let Err(error) = session.spclient().put_connect_state_inactive(false).await {
            log::debug!("connect state: could not mark the device idle: {error}");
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
                    state.inactive(&session).await;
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
            });
            for reason in [
                PutStateReason::NEW_DEVICE,
                PutStateReason::PLAYER_STATE_CHANGED,
            ] {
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
                            "{reason:?}: ours={} active={} track={} playing={} devices={:?}",
                            session.device_id(),
                            cluster.active_device_id,
                            cluster.player_state.track.uri,
                            cluster.player_state.is_playing,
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
            state.inactive(&session).await;
        });
    }

    #[test]
    fn a_new_song_and_a_pause_are_sent_but_playing_on_is_not() {
        let mut reporter = Reporter::default();
        let start = Instant::now();
        let song = spotify("spotify:track:a");
        assert!(reporter.next(Some(&song), true, 0, start).is_some());
        // Four seconds of ordinary playback say nothing new.
        let later = start + Duration::from_secs(4);
        assert_eq!(reporter.next(Some(&song), true, 4_100, later), None);
        let paused = reporter
            .next(Some(&song), false, 4_200, later)
            .expect("a pause is news")
            .expect("still a song");
        assert!(!paused.playing);
        assert_eq!(paused.position_ms, 4_200);
        // A pause stays still, so the clock does not move the expected position.
        let much_later = later + Duration::from_secs(60);
        assert_eq!(reporter.next(Some(&song), false, 4_200, much_later), None);
    }

    #[test]
    fn a_seek_or_a_different_song_is_sent() {
        let mut reporter = Reporter::default();
        let start = Instant::now();
        let song = spotify("spotify:track:a");
        reporter.next(Some(&song), true, 0, start);
        let jumped = reporter
            .next(Some(&song), true, 90_000, start + Duration::from_secs(1))
            .expect("a seek is news")
            .expect("still a song");
        assert_eq!(jumped.position_ms, 90_000);
        let other = spotify("spotify:track:b");
        let changed = reporter
            .next(Some(&other), true, 0, start + Duration::from_secs(2))
            .expect("a new song is news")
            .expect("a song");
        assert_eq!(changed.uri, "spotify:track:b");
    }

    #[test]
    fn stopping_is_said_once_and_local_files_are_never_reported() {
        let mut reporter = Reporter::default();
        let start = Instant::now();
        let song = spotify("spotify:track:a");
        reporter.next(Some(&song), true, 0, start);
        assert_eq!(reporter.next(None, false, 0, start), Some(None));
        assert_eq!(reporter.next(None, false, 0, start), None);
        let local = track(Some("spotify:local:::x:1"), Provider::Local);
        assert_eq!(reporter.next(Some(&local), true, 0, start), None);
    }

    #[test]
    fn the_position_never_passes_the_end() {
        let mut reporter = Reporter::default();
        let song = spotify("spotify:track:a");
        let report = reporter
            .next(Some(&song), true, 999_999, Instant::now())
            .unwrap()
            .unwrap();
        assert_eq!(report.position_ms, 200_000);
    }
}
