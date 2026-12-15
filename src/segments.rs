//! What a service heard, as a transcript's segments: words gathered into phrases, each with the radio talking.

use trunk_recorder_plugin::{Segment, SrcEntry};

use crate::provider::{Heard, Piece};

/// A pause this long between words starts a new segment.
const PAUSE_MS: u32 = 1000;

/// The radio talking `ms` into the audio.
fn radio_at(srcs: &[SrcEntry], ms: u32) -> Option<u32> {
    let talking = srcs.iter().filter(|s| s.pos * 1000.0 <= ms as f64).max_by(|a, b| a.pos.total_cmp(&b.pos))?;
    u32::try_from(talking.src).ok().filter(|&r| r > 0)
}

/// `heard`'s segments. A piece is the radio's that was talking at its middle.
pub fn segments(heard: &Heard, srcs: &[SrcEntry]) -> Vec<Segment> {
    let radio = |p: &Piece| radio_at(srcs, (p.start_ms + p.end_ms) / 2);
    let segment = |p: &Piece| Segment { start_ms: p.start_ms, end_ms: p.end_ms, text: p.text.clone(), unit: radio(p), confidence: p.confidence };
    if !heard.by_word {
        return heard.pieces.iter().map(segment).map(trimmed).collect();
    }
    let mut out: Vec<Segment> = Vec::new();
    // Words in the last segment, for its mean confidence.
    let mut n = 0.0;
    for p in &heard.pieces {
        match out.last_mut() {
            Some(s) if s.unit == radio(p) && p.start_ms.saturating_sub(s.end_ms) < PAUSE_MS => {
                s.text.push_str(&p.text);
                s.end_ms = p.end_ms.max(s.end_ms);
                s.confidence = s.confidence.zip(p.confidence).map(|(a, b)| (a * n + b) / (n + 1.0));
                n += 1.0;
            }
            _ => {
                out.push(segment(p));
                n = 1.0;
            }
        }
    }
    out.into_iter().map(trimmed).collect()
}

fn trimmed(mut s: Segment) -> Segment {
    s.text = s.text.trim().to_string();
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(start_ms: u32, end_ms: u32, text: &str, confidence: f32) -> Piece {
        Piece { start_ms, end_ms, text: text.into(), confidence: Some(confidence) }
    }

    fn src(src: i64, pos: f64) -> SrcEntry {
        SrcEntry { src, pos, ..Default::default() }
    }

    #[test]
    fn words_gather_by_radio_and_pause() {
        let pieces = vec![
            piece(100, 400, " Engine", 1.0),
            piece(400, 700, " four.", 0.5),
            // The next radio, its first word starting a hair before the recorder placed it.
            piece(1950, 2400, " Go", 0.8),
            piece(2400, 2600, " ahead.", 0.8),
            piece(5000, 5400, " Clear.", 0.9),
        ];
        let heard = Heard { by_word: true, pieces, ..Default::default() };
        let got = segments(&heard, &[src(101, 0.0), src(202, 2.0)]);
        let says: Vec<_> = got.iter().map(|s| (s.start_ms, s.end_ms, s.text.as_str(), s.unit, s.confidence)).collect();
        assert_eq!(
            says,
            [(100, 700, "Engine four.", Some(101), Some(0.75)), (1950, 2600, "Go ahead.", Some(202), Some(0.8)), (5000, 5400, "Clear.", Some(202), Some(0.9))]
        );
    }

    #[test]
    fn phrases_stay_as_they_are_and_an_unknown_radio_is_none() {
        let heard = Heard { pieces: vec![piece(0, 900, " One", 0.9), piece(900, 1500, " Two", 0.9)], ..Default::default() };
        let got = segments(&heard, &[src(0, 0.0)]);
        assert_eq!(got.iter().map(|s| (s.text.as_str(), s.unit)).collect::<Vec<_>>(), [("One", None), ("Two", None)]);
        assert_eq!(segments(&heard, &[])[0].unit, None);
    }
}
