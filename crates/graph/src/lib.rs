//! Lane (column) assignment for the commit graph.
//!
//! The first parent continues in the same column if possible. In the new view connections to different parents run
//! separately up to the actual node.

mod history;
pub use history::{History, Trace};

/// Drawing information for one row. All values are column indexes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    /// Column of the commit's node.
    pub col: usize,
    /// Lanes that pass through the row vertically from top to bottom.
    pub pass: Vec<usize>,
    /// Lanes that come from above the row and join the node (may include `col`).
    pub incoming: Vec<usize>,
    /// Lanes that go down from the node to below the row; the first one is the first parent's lane.
    pub outgoing: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub rows: Vec<Row>,
    /// The largest number of columns in use at the same time (for the graph's width).
    pub max_cols: usize,
}

pub fn layout<'a, T: PartialEq + Copy + 'a>(
    commits: impl IntoIterator<Item = (T, &'a [T])>,
) -> Layout {
    build(commits, false)
}

/// Draw every connection separately, even if the same parent is used more than once.
pub fn independent_layout<'a, T: PartialEq + Copy + 'a>(
    commits: impl IntoIterator<Item = (T, &'a [T])>,
) -> Layout {
    build(commits, true)
}

fn build<'a, T: PartialEq + Copy + 'a>(
    commits: impl IntoIterator<Item = (T, &'a [T])>,
    independent: bool,
) -> Layout {
    let mut lanes: Vec<Option<T>> = Vec::new();
    let mut out = Layout::default();
    // Columns that ended in the previous row; not given to a new line in this row.
    let mut ended: Vec<usize> = Vec::new();

    for (id, parents) in commits {
        let incoming: Vec<usize> = positions(&lanes, id);
        let pass: Vec<usize> = lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.is_some() && **l != Some(id))
            .map(|(i, _)| i)
            .collect();
        for &i in &incoming {
            lanes[i] = None;
        }
        let col = match incoming.first() {
            Some(&c) => c,
            None => free_slot(&mut lanes, &ended),
        };

        let mut outgoing = Vec::with_capacity(parents.len());
        if let Some((first, rest)) = parents.split_first() {
            lanes[col] = Some(*first);
            outgoing.push(col);
            for p in rest {
                let k = match lanes.iter().position(|l| !independent && *l == Some(*p)) {
                    Some(k) => k,
                    None => {
                        let k = free_slot(&mut lanes, &ended);
                        lanes[k] = Some(*p);
                        k
                    }
                };
                outgoing.push(k);
            }
        }

        ended = incoming.iter().copied().filter(|&i| lanes.get(i).is_none_or(Option::is_none)).collect();
        out.max_cols = out.max_cols.max(lanes.len()).max(col + 1);
        while lanes.last() == Some(&None) {
            lanes.pop();
        }
        out.rows.push(Row { col, pass, incoming, outgoing });
    }
    out
}

fn positions<T: PartialEq + Copy>(lanes: &[Option<T>], id: T) -> Vec<usize> {
    lanes
        .iter()
        .enumerate()
        .filter(|(_, l)| **l == Some(id))
        .map(|(i, _)| i)
        .collect()
}

/// The first free column; those in `blocked` are skipped, and a new column is opened on the right if needed.
fn free_slot<T>(lanes: &mut Vec<Option<T>>, blocked: &[usize]) -> usize {
    let mut i = 0;
    loop {
        if i == lanes.len() {
            lanes.push(None);
        }
        if lanes[i].is_none() && !blocked.contains(&i) {
            return i;
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(commits: &[(u8, &[u8])]) -> Layout {
        layout(commits.iter().map(|(id, p)| (*id, *p)))
    }

    #[test]
    fn parallel_branches_stay_distinct_until_the_common_commit() {
        // 14 consecutive merges and 14 different branches that start from the same point.
        let mut parents: Vec<Vec<usize>> = (0..14).map(|i| vec![if i == 13 { 28 } else { i + 1 }, 14 + i]).collect();
        parents.extend((0..14).map(|_| vec![28]));
        parents.push(vec![]);
        let classic = layout(parents.iter().enumerate().map(|(i, p)| (i, p.as_slice())));
        assert_eq!(classic.max_cols, 15);
        let graph = independent_layout(parents.iter().enumerate().map(|(i, p)| (i, p.as_slice())));
        assert_eq!(graph.max_cols, 15);
        assert_eq!(graph.rows[28].incoming.len(), 15);
        for i in 0..14 {
            assert_eq!(graph.rows[i].outgoing, [0, i + 1]);
            assert_eq!(graph.rows[i + 14].col, i + 1);
        }
        for pair in graph.rows.windows(2) {
            let mut bottom = pair[0].pass.clone();
            bottom.extend(&pair[0].outgoing);
            bottom.sort_unstable();
            bottom.dedup();
            let mut top = pair[1].pass.clone();
            top.extend(&pair[1].incoming);
            top.sort_unstable();
            assert_eq!(bottom, top);
        }
    }

    #[test]
    fn secondary_parent_already_on_a_track_still_gets_its_own_edge() {
        let cs: &[(u8, &[u8])] = &[(5, &[3, 2]), (4, &[1, 2]), (3, &[1]), (2, &[1]), (1, &[])];
        let g = independent_layout(cs.iter().map(|(id, p)| (*id, *p)));
        assert_ne!(g.rows[0].outgoing[1], g.rows[1].outgoing[1]);
        assert_eq!(g.rows[3].incoming.len(), 2);
    }

    #[test]
    fn linear_history_stays_in_column_zero() {
        let l = run(&[(3, &[2]), (2, &[1]), (1, &[])]);
        assert!(l.rows.iter().all(|r| r.col == 0));
        assert_eq!(l.rows[0].incoming, Vec::<usize>::new());
        assert_eq!(l.rows[1].incoming, vec![0]);
        assert_eq!(l.rows[2].outgoing, Vec::<usize>::new());
        assert_eq!(l.max_cols, 1);
    }

    #[test]
    fn merge_opens_second_lane_and_closes_at_base() {
        // 4 = merge(3, 2); 3 -> 1; 2 -> 1
        let l = run(&[(4, &[3, 2]), (3, &[1]), (2, &[1]), (1, &[])]);
        assert_eq!(l.rows[0].outgoing, vec![0, 1]);
        assert_eq!((l.rows[1].col, l.rows[1].pass.clone()), (0, vec![1]));
        assert_eq!(l.rows[2].col, 1);
        assert_eq!((l.rows[3].col, l.rows[3].incoming.clone()), (0, vec![0, 1]));
        assert_eq!(l.max_cols, 2);
    }

    #[test]
    fn two_tips_fork_from_same_parent() {
        let l = run(&[(3, &[1]), (2, &[1]), (1, &[])]);
        assert_eq!(l.rows[1].col, 1);
        assert_eq!(l.rows[2].incoming, vec![0, 1]);
    }

    #[test]
    fn freed_column_is_reused_after_a_row() {
        // The lane of 3 (column 1) closes at 2. The tip right below it, 7, doesn't take column 1 (gets column 2); the
        // tip one row later, 8, does.
        let l = run(&[(5, &[4, 3]), (3, &[2]), (4, &[2]), (2, &[1]), (7, &[1]), (8, &[1]), (1, &[])]);
        assert_eq!(l.rows[4].col, 2);
        assert_eq!(l.rows[5].col, 1);
    }

    #[test]
    fn unrelated_history_after_root_gets_its_own_column() {
        // 2 is a root commit (no parent); 9 right below it is the tip of an unrelated history.
        let l = run(&[(3, &[2]), (2, &[]), (9, &[8]), (8, &[])]);
        assert_eq!((l.rows[1].col, l.rows[2].col, l.rows[3].col), (0, 1, 1));
        assert_eq!(l.max_cols, 2);
    }
}
