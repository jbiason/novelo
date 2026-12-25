//! Where each note of a thread goes in its map.
//!
//! The map grows down: each note is below the one it follows, and centered over
//! its own followups, which go from left to right. Every note without followups
//! has a column for itself, so boxes never overlap.

use novelo_core::Thread;

pub const BOX_WIDTH: f32 = 176.0;
pub const BOX_HEIGHT: f32 = 72.0;
const GAP_X: f32 = 16.0;
const GAP_Y: f32 = 36.0;

/// Around everything, for the outlines.
const MARGIN: f32 = 4.0;

#[derive(Debug)]
pub struct Map {
    pub width: f32,
    pub height: f32,
    /// In the order of the thread's entries.
    pub places: Vec<Place>,
}

/// The place of a note, by the corner of its box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub x: f32,
    pub y: f32,
    /// The index of the note that it follows.
    pub parent: Option<usize>,
}

impl Map {
    pub fn new(thread: &Thread) -> Self {
        let depths: Vec<usize> = thread.entries.iter().map(|entry| entry.depth).collect();
        Self::from_depths(&depths)
    }

    /// Notes are in reading order, so their depths are enough to know which one
    /// each of them follows.
    fn from_depths(depths: &[usize]) -> Self {
        // The last note seen at each depth.
        let mut path: Vec<usize> = Vec::new();
        let mut places = Vec::with_capacity(depths.len());
        let mut columns: f32 = 0.0;
        for (index, &depth) in depths.iter().enumerate() {
            path.truncate(depth);
            places.push(Place {
                x: MARGIN + columns * (BOX_WIDTH + GAP_X),
                y: MARGIN + depth as f32 * (BOX_HEIGHT + GAP_Y),
                parent: path.last().copied(),
            });
            path.push(index);
            if depths.get(index + 1).is_none_or(|&next| next <= depth) {
                columns += 1.0;
            }
        }

        // From the end, every followup has its place before what it follows.
        let mut spans: Vec<Option<(f32, f32)>> = vec![None; places.len()];
        for index in (0..places.len()).rev() {
            if let Some((first, last)) = spans[index] {
                places[index].x = (first + last) / 2.0;
            }
            let Place { x, parent, .. } = places[index];
            if let Some(parent) = parent {
                let last = spans[parent].map_or(x, |(_, last)| last);
                spans[parent] = Some((x, last));
            }
        }

        let rows = depths.iter().max().map_or(0, |depth| depth + 1) as f32;
        let size =
            |boxes: f32, size: f32, gap: f32| (boxes * (size + gap) - gap).max(0.0) + 2.0 * MARGIN;
        Self {
            width: size(columns, BOX_WIDTH, GAP_X),
            height: size(rows, BOX_HEIGHT, GAP_Y),
            places,
        }
    }

    /// The lines from each note to its followups, as an SVG path.
    pub fn lines(&self) -> String {
        let mut lines = String::new();
        for place in &self.places {
            let Some(parent) = place.parent else { continue };
            let from = self.places[parent];
            let middle = |place: Place| place.x + BOX_WIDTH / 2.0;
            let bottom = from.y + BOX_HEIGHT;
            lines += &format!("M{} {}V{}", middle(from), bottom, bottom + GAP_Y / 2.0);
            lines += &format!("H{}V{}", middle(*place), place.y);
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The columns and rows, which can be between two columns.
    fn cells(depths: &[usize]) -> Vec<(f32, f32)> {
        let places = Map::from_depths(depths).places.into_iter();
        places
            .map(|place| {
                let column = (place.x - MARGIN) / (BOX_WIDTH + GAP_X);
                (column, (place.y - MARGIN) / (BOX_HEIGHT + GAP_Y))
            })
            .collect()
    }

    #[test]
    fn a_chain_is_a_column() {
        assert_eq!(cells(&[0, 1, 2]), [(0.0, 0.0), (0.0, 1.0), (0.0, 2.0)]);
        let map = Map::from_depths(&[0, 1, 2]);
        assert_eq!(map.width, BOX_WIDTH + 2.0 * MARGIN);
        assert_eq!(map.height, 3.0 * BOX_HEIGHT + 2.0 * GAP_Y + 2.0 * MARGIN);
    }

    #[test]
    fn notes_are_centered_over_their_followups() {
        assert_eq!(cells(&[0, 1, 1]), [(0.5, 0.0), (0.0, 1.0), (1.0, 1.0)]);
        // The first followup has two of its own.
        let expected = [(1.25, 0.0), (0.5, 1.0), (0.0, 2.0), (1.0, 2.0), (2.0, 1.0)];
        assert_eq!(cells(&[0, 1, 2, 2, 1]), expected);
    }

    #[test]
    fn knows_what_each_note_follows() {
        let map = Map::from_depths(&[0, 1, 2, 2, 1, 2]);
        let parents: Vec<_> = map.places.iter().map(|place| place.parent).collect();
        assert_eq!(parents, [None, Some(0), Some(1), Some(1), Some(0), Some(4)]);
        assert_eq!(map.lines().matches('M').count(), 5);
    }

    #[test]
    fn boxes_never_overlap_and_stay_inside() {
        // Every thread of up to seven notes.
        let mut threads: Vec<Vec<usize>> = vec![vec![0]];
        for _ in 0..6 {
            let longer = threads.iter().flat_map(|thread| {
                let deepest = thread[thread.len() - 1] + 1;
                (1..=deepest).map(|depth| [thread.as_slice(), &[depth]].concat())
            });
            let longer: Vec<_> = longer.collect();
            for thread in &longer {
                let map = Map::from_depths(thread);
                for (index, a) in map.places.iter().enumerate() {
                    assert!(a.x >= MARGIN && a.x + BOX_WIDTH + MARGIN <= map.width + 0.01);
                    assert!(a.y >= MARGIN && a.y + BOX_HEIGHT + MARGIN <= map.height + 0.01);
                    for b in &map.places[index + 1..] {
                        let apart = (a.x - b.x).abs() >= BOX_WIDTH + GAP_X - 0.01;
                        assert!(a.y != b.y || apart, "{thread:?}");
                    }
                }
            }
            threads = longer;
        }
    }
}
