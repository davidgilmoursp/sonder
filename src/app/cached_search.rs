//! Small references into already-loaded library slices, never a duplicate index.
use super::*;

pub(super) const LIMIT: usize = 6;
/// Favourites, songs played lately, liked songs, then local files.
pub(super) const SOURCES: usize = 4;

#[derive(Clone)]
pub(super) struct Match {
    collection: usize,
    index: usize,
    provider: model::Provider,
    source_id: Arc<str>,
    score: u32,
}

impl Match {
    pub fn resolve<'a>(&self, library: &'a library::Library) -> Option<&'a model::Track> {
        let slices = [
            library.favorites(),
            library.recently_played(),
            library.liked_tracks(),
            library.local_tracks(),
        ];
        slices[self.collection].get(self.index).filter(|track| {
            track.provider == self.provider && track.source_id == self.source_id.as_ref()
        })
    }
}

/// How well `text` answers `word`: the whole text, its start, the start of one
/// of its words, or just somewhere inside it. Nothing when it is absent.
fn fit(text: &str, word: &str) -> Option<u32> {
    let contains = |text: &str, needle: &str| {
        if needle.is_ascii() {
            text.as_bytes()
                .windows(needle.len())
                .position(|part| part.eq_ignore_ascii_case(needle.as_bytes()))
        } else if text.is_ascii() {
            // Lowercasing ASCII never produces the non-ASCII character sought.
            None
        } else {
            text.to_lowercase().find(needle)
        }
    };
    let at = contains(text, word)?;
    if text.len() == word.len() {
        return Some(4);
    }
    if at == 0 {
        return Some(3);
    }
    let boundary = text[..at]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_alphanumeric());
    Some(if boundary { 2 } else { 1 })
}

/// The best few matches, strongest first. A title that is, starts with or has
/// a word starting with what was typed beats an artist or album that only
/// contains it; ties go to favourites, then recent plays, then the rest.
pub(super) fn find(query: &str, sources: &[Arc<[model::Track]>; SOURCES]) -> Vec<Match> {
    let query = query.to_lowercase();
    let words: Vec<_> = query.split_whitespace().take(8).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut matches: Vec<Match> = Vec::new();
    for (collection, tracks) in sources.iter().enumerate() {
        for (index, track) in tracks.iter().enumerate() {
            let mut score = 0;
            let mut every_word = true;
            for word in &words {
                let best = [
                    fit(&track.title, word).map(|fit| fit * 10),
                    fit(&track.artist, word).map(|fit| fit * 4),
                    fit(&track.album, word).map(|fit| fit * 2),
                ]
                .into_iter()
                .flatten()
                .max();
                match best {
                    Some(best) => score += best,
                    None => {
                        every_word = false;
                        break;
                    }
                }
            }
            if !every_word {
                continue;
            }
            // Where it came from only breaks ties.
            score = score * 8 + [3, 2, 1, 0][collection];
            if let Some(found) = matches.iter_mut().find(|found| {
                found.provider == track.provider && found.source_id.as_ref() == track.source_id
            }) {
                if score > found.score {
                    found.score = score;
                    found.collection = collection;
                    found.index = index;
                }
                continue;
            }
            matches.push(Match {
                collection,
                index,
                provider: track.provider,
                source_id: Arc::from(track.source_id.as_str()),
                score,
            });
        }
    }
    // Stable, so equal scores keep the order the sources listed them in.
    matches.sort_by_key(|found| std::cmp::Reverse(found.score));
    matches.truncate(LIMIT);
    matches
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_support::track;
    #[test]
    fn cached_matches_are_bounded_deduplicated_and_search_multiple_fields() {
        let mut song = track(0);
        song.title = "BLUE Train".into();
        song.artist = "John Coltrane".into();
        let sources = [
            vec![song.clone()].into(),
            vec![song.clone()].into(),
            (0..40)
                .map(|i| {
                    let mut t = song.clone();
                    t.source_id = format!("track-{i}");
                    t
                })
                .collect::<Vec<_>>()
                .into(),
            Arc::default(),
        ];
        let result = find("blue coltrane", &sources);
        assert_eq!(result.len(), LIMIT);
        assert_eq!(result[0].collection, 0);
        assert_eq!(
            result
                .iter()
                .filter(|found| found.source_id.as_ref() == song.source_id)
                .count(),
            1
        );
        assert!(find("missing", &sources).is_empty());
    }
    #[test]
    fn a_title_that_starts_with_the_query_beats_one_that_only_contains_it() {
        let mut contains = track(1);
        contains.title = "Something About Heat".into();
        let mut starts = track(2);
        starts.title = "Heat Waves".into();
        let mut artist_only = track(3);
        artist_only.title = "Unrelated".into();
        artist_only.artist = "Heat".into();
        let sources = [
            Arc::default(),
            vec![contains.clone()].into(),
            vec![artist_only.clone(), starts.clone()].into(),
            Arc::default(),
        ];
        let found = find("heat", &sources);
        let ids: Vec<_> = found.iter().map(|m| m.source_id.to_string()).collect();
        assert_eq!(ids[0], starts.source_id, "{ids:?}");
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[1], contains.source_id, "a word in a title comes next");
        assert_eq!(ids[2], artist_only.source_id, "the artist alone is weakest");
    }

    #[test]
    fn unicode_and_empty_queries_are_handled() {
        let mut song = track(0);
        song.title = "ÉTÉ".into();
        let sources = [
            vec![song].into(),
            Arc::default(),
            Arc::default(),
            Arc::default(),
        ];
        assert_eq!(find("été", &sources).len(), 1);
        assert!(find("  ", &sources).is_empty());
    }
}
