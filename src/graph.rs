//! Lane layout of the commit graph.
//!
//! Commits are processed in topological order. Each lane remembers which
//! commit it is waiting for; a commit takes the first lane waiting for it (or a
//! free one), then hands its lane to its first parent and opens new lanes for
//! the other parents. Lanes never move sideways, which keeps the drawing simple
//! and stable while scrolling.

use git2::Oid;

use crate::git::CommitInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pos {
    Top,
    Center,
    Bottom,
}

/// A line drawn inside a row, from one lane to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub from: (usize, Pos),
    pub to: (usize, Pos),
    /// Lane whose color is used.
    pub color: usize,
}

#[derive(Clone, Debug, Default)]
pub struct GraphRow {
    /// Lane holding the commit dot.
    pub lane: usize,
    pub segments: Vec<Segment>,
    /// Number of lanes used by this row (for column width).
    pub width: usize,
}

pub fn layout(commits: &[CommitInfo]) -> Vec<GraphRow> {
    let mut lanes: Vec<Option<Oid>> = Vec::new();
    let mut rows = Vec::with_capacity(commits.len());

    fn alloc(lanes: &mut Vec<Option<Oid>>) -> usize {
        match lanes.iter().position(Option::is_none) {
            Some(i) => i,
            None => {
                lanes.push(None);
                lanes.len() - 1
            }
        }
    }

    for c in commits {
        let lane = match lanes.iter().position(|l| *l == Some(c.id)) {
            Some(i) => i,
            None => alloc(&mut lanes),
        };
        let mut segments = Vec::new();

        // Upper half: lines coming from the previous row.
        for (i, l) in lanes.iter().enumerate() {
            match l {
                Some(id) if *id == c.id => segments.push(Segment {
                    from: (i, Pos::Top),
                    to: (lane, Pos::Center),
                    color: i,
                }),
                Some(_) => segments.push(Segment {
                    from: (i, Pos::Top),
                    to: (i, Pos::Bottom),
                    color: i,
                }),
                None => {}
            }
        }
        // Every lane that was waiting for this commit is now merged into it.
        for l in lanes.iter_mut() {
            if *l == Some(c.id) {
                *l = None;
            }
        }

        // Lower half: lines towards the parents.
        for (n, p) in c.parents.iter().enumerate() {
            let target = match lanes.iter().position(|l| *l == Some(*p)) {
                // The first parent is already awaited by a lane further right:
                // bring that lane into ours so the first-parent chain stays
                // straight and lanes drift to the left.
                Some(j) if n == 0 && j > lane => {
                    if let Some(s) = segments
                        .iter_mut()
                        .find(|s| s.from == (j, Pos::Top) && s.to == (j, Pos::Bottom))
                    {
                        s.to = (lane, Pos::Bottom);
                    }
                    lanes[j] = None;
                    lanes[lane] = Some(*p);
                    lane
                }
                Some(j) => j,
                None if n == 0 => {
                    lanes[lane] = Some(*p);
                    lane
                }
                None => {
                    let j = alloc(&mut lanes);
                    lanes[j] = Some(*p);
                    j
                }
            };
            segments.push(Segment {
                from: (lane, Pos::Center),
                to: (target, Pos::Bottom),
                color: if n == 0 { lane } else { target },
            });
        }

        while lanes.last() == Some(&None) {
            lanes.pop();
        }
        let width = segments
            .iter()
            .flat_map(|s| [s.from.0, s.to.0])
            .chain([lane])
            .max()
            .unwrap_or(0)
            + 1;
        rows.push(GraphRow {
            lane,
            segments,
            width,
        });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oid(n: u8) -> Oid {
        Oid::from_bytes(&[n; 20]).unwrap()
    }

    fn commit(id: u8, parents: &[u8]) -> CommitInfo {
        CommitInfo {
            id: oid(id),
            parents: parents.iter().map(|p| oid(*p)).collect(),
            summary: String::new(),
            message: String::new(),
            author: String::new(),
            email: String::new(),
            time: 0,
            refs: vec![],
        }
    }

    #[test]
    fn linear_history_uses_one_lane() {
        let rows = layout(&[commit(3, &[2]), commit(2, &[1]), commit(1, &[])]);
        assert!(rows.iter().all(|r| r.lane == 0 && r.width == 1));
    }

    #[test]
    fn merge_opens_and_closes_a_lane() {
        //   4  merge of 3 and 2
        //   |\
        //   3 |
        //   | 2
        //   |/
        //   1
        let rows = layout(&[
            commit(4, &[3, 2]),
            commit(3, &[1]),
            commit(2, &[1]),
            commit(1, &[]),
        ]);
        assert_eq!(
            rows.iter().map(|r| r.lane).collect::<Vec<_>>(),
            [0, 0, 1, 0]
        );
        // Commit 2 joins lane 0 which already waits for commit 1.
        assert!(rows[2].segments.contains(&Segment {
            from: (1, Pos::Center),
            to: (0, Pos::Bottom),
            color: 1,
        }));
        assert_eq!(rows[3].width, 1);
    }

    #[test]
    fn first_parent_chain_stays_in_its_lane() {
        // 7 merges 5 into 6; 4 (first parent of 6's chain) merges 2, while
        // the lane opened for 5 already waits for 3.
        let rows = layout(&[
            commit(7, &[6, 5]),
            commit(6, &[4]),
            commit(5, &[3]),
            commit(4, &[3, 2]),
            commit(3, &[1]),
            commit(2, &[1]),
            commit(1, &[]),
        ]);
        let lanes: Vec<_> = rows.iter().map(|r| r.lane).collect();
        assert_eq!(lanes, [0, 0, 1, 0, 0, 1, 0]);
    }
}
