//! What a song sounds like in numbers: tempo, key, energy and loudness.
//!
//! Spotify's apps ask the playback session's push services for these. One
//! request answers for many songs, so "X-ray" on a whole playlist is a handful
//! of requests rather than one per song, and nothing is downloaded or analysed
//! on this computer. It is a private endpoint, so a failure is an ordinary
//! answer: the columns stay empty.
use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result, anyhow};
use librespot::core::session::Session;
use serde::{Deserialize, Serialize};

/// Songs asked about in one request. Spotify answered 200 at once when tried;
/// this stays well inside that.
pub const BATCH: usize = 100;

/// By Spotify song id.
pub type TrackFeatures = Arc<HashMap<String, AudioFeatures>>;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct AudioFeatures {
    /// Beats per minute.
    pub tempo: f32,
    /// The pitch class of the key, 0 (C) to 11 (B); -1 when Spotify could not tell.
    pub key: i8,
    /// 1 for major, 0 for minor.
    pub mode: u8,
    /// How intense and active it feels, 0 to 1.
    pub energy: f32,
    /// Decibels, usually between -60 and 0.
    pub loudness: f32,
    pub danceability: f32,
    /// How cheerful it sounds, 0 to 1.
    pub valence: f32,
}

const NOTES: [&str; 12] = [
    "C", "C♯", "D", "E♭", "E", "F", "F♯", "G", "A♭", "A", "B♭", "B",
];
/// The Camelot wheel number for each pitch class, which DJs use to find songs
/// that mix: the same number, or one step either way, on the same letter.
const CAMELOT_MAJOR: [u8; 12] = [8, 3, 10, 5, 12, 7, 2, 9, 4, 11, 6, 1];
const CAMELOT_MINOR: [u8; 12] = [5, 12, 7, 2, 9, 4, 11, 6, 1, 8, 3, 10];

impl AudioFeatures {
    /// The tempo as a whole number, which is how it is read.
    pub fn bpm(&self) -> u32 {
        self.tempo.round().max(0.) as u32
    }

    fn pitch(&self) -> Option<usize> {
        usize::try_from(self.key).ok().filter(|key| *key < 12)
    }

    /// "A♭ maj" or "C♯ min".
    pub fn key_name(&self) -> Option<String> {
        let note = NOTES[self.pitch()?];
        Some(format!(
            "{note} {}",
            if self.mode == 1 { "maj" } else { "min" }
        ))
    }

    /// "4B" or "8A": see [`CAMELOT_MAJOR`].
    pub fn camelot(&self) -> Option<String> {
        let pitch = self.pitch()?;
        Some(if self.mode == 1 {
            format!("{}B", CAMELOT_MAJOR[pitch])
        } else {
            format!("{}A", CAMELOT_MINOR[pitch])
        })
    }
}

/// A Spotify track id is 22 letters and digits. Anything else is never put
/// into a request.
fn is_track_id(id: &str) -> bool {
    id.len() == 22 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

#[derive(Deserialize)]
struct Batch {
    #[serde(default)]
    audio_features: Vec<Option<Entry>>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    #[serde(default)]
    tempo: f32,
    #[serde(default = "no_key")]
    key: i8,
    #[serde(default)]
    mode: u8,
    #[serde(default)]
    energy: f32,
    #[serde(default)]
    loudness: f32,
    #[serde(default)]
    danceability: f32,
    #[serde(default)]
    valence: f32,
}

fn no_key() -> i8 {
    -1
}

/// Songs Spotify knows nothing about come back as `null`, and are left out.
fn parse(bytes: &[u8]) -> Result<Vec<(String, AudioFeatures)>> {
    let batch: Batch = serde_json::from_slice(bytes).context("could not read Spotify's answer")?;
    Ok(batch
        .audio_features
        .into_iter()
        .flatten()
        .filter(|entry| entry.tempo > 0.)
        .map(|entry| {
            (
                entry.id,
                AudioFeatures {
                    tempo: entry.tempo,
                    key: entry.key,
                    mode: entry.mode,
                    energy: entry.energy.clamp(0., 1.),
                    loudness: entry.loudness,
                    danceability: entry.danceability.clamp(0., 1.),
                    valence: entry.valence.clamp(0., 1.),
                },
            )
        })
        .collect())
}

/// The features of these songs, by song id, in one request per [`BATCH`].
pub async fn fetch(session: &Session, ids: &[String]) -> Result<HashMap<String, AudioFeatures>> {
    crate::made_for_you::wait_until_ready(session).await?;
    let mut found = HashMap::new();
    for chunk in ids.chunks(BATCH) {
        let chunk: Vec<&str> = chunk
            .iter()
            .map(String::as_str)
            .filter(|id| is_track_id(id))
            .collect();
        if chunk.is_empty() {
            continue;
        }
        let bytes = session
            .spclient()
            .request_as_json(
                &reqwest::Method::GET,
                &format!(
                    "/audio-attributes/v1/audio-features?ids={}",
                    chunk.join(",")
                ),
                None,
                None,
            )
            .await
            .map_err(|error| anyhow!("Spotify would not share song details: {error}"))?;
        found.extend(parse(&bytes)?);
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn features(key: i8, mode: u8) -> AudioFeatures {
        AudioFeatures {
            tempo: 113.309,
            key,
            mode,
            energy: 0.9,
            loudness: -11.8,
            danceability: 0.7,
            valence: 0.9,
        }
    }

    #[test]
    fn keys_are_named_and_placed_on_the_camelot_wheel() {
        // What Spotify sent for "Never Gonna Give You Up": key 8, major.
        let song = features(8, 1);
        assert_eq!(song.key_name().as_deref(), Some("A♭ maj"));
        assert_eq!(song.camelot().as_deref(), Some("4B"));
        // A minor and C major are relatives, so they share a number.
        assert_eq!(features(9, 0).camelot().as_deref(), Some("8A"));
        assert_eq!(features(0, 1).camelot().as_deref(), Some("8B"));
        assert_eq!(features(0, 0).camelot().as_deref(), Some("5A"));
        assert_eq!(features(11, 1).camelot().as_deref(), Some("1B"));
    }

    #[test]
    fn an_unknown_key_says_nothing() {
        let song = features(-1, 1);
        assert_eq!(song.key_name(), None);
        assert_eq!(song.camelot(), None);
        assert_eq!(features(12, 1).camelot(), None);
    }

    #[test]
    fn the_tempo_is_rounded() {
        assert_eq!(features(0, 1).bpm(), 113);
        let mut fast = features(0, 1);
        fast.tempo = 127.5;
        assert_eq!(fast.bpm(), 128);
    }

    #[test]
    fn a_batch_is_read_and_unknown_songs_are_left_out() {
        let found = parse(
            br#"{"audio_features":[
                {"id":"4uLU6hMCjMI75M1A2tKUQC","tempo":113.309,"key":8,"mode":1,
                 "energy":0.939,"loudness":-11.823,"danceability":0.721,"valence":0.914,
                 "time_signature":4,"type":"audio_features"},
                null,
                {"id":"zeroTempoSongxxxxxxxxxx","tempo":0.0,"key":-1,"mode":0,"energy":0.1}
            ]}"#,
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "4uLU6hMCjMI75M1A2tKUQC");
        assert_eq!(found[0].1.bpm(), 113);
        assert_eq!(found[0].1.camelot().as_deref(), Some("4B"));
    }

    #[test]
    fn an_empty_or_odd_answer_is_not_a_panic() {
        assert!(parse(b"{}").unwrap().is_empty());
        assert!(parse(b"nonsense").is_err());
    }

    #[test]
    fn only_real_track_ids_are_asked_about() {
        assert!(is_track_id("4uLU6hMCjMI75M1A2tKUQC"));
        assert!(!is_track_id("4uLU6hMCjMI75M1A2tKUQC,evil"));
        assert!(!is_track_id(""));
    }
}
