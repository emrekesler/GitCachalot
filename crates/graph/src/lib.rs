//! Commit graph lane (kolon) ataması.
//!
//! Tek geçişli algoritma: commit'ler çocuktan ebeveyne doğru
//! sıralı gelir. Her lane "beklediği" commit'i tutar. İlk ebeveyn commit'in
//! kolonunu devralır, diğer ebeveynler (merge) boş bir kolona yerleşir ya da o
//! ebeveyni zaten bekleyen lane'e bağlanır. Lane'ler kaymaz; boşalan kolonlar
//! sonradan yeniden kullanılır, ama hemen alttaki satırda değil: orada başka bir hat
//! başlarsa (örn. ilişkisiz ikinci bir geçmiş) biten hatla aynı çizgide duruyor gibi görünür.

/// Bir satırın çizim bilgisi. Tüm değerler kolon indeksidir.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Row {
    /// Commit düğümünün kolonu.
    pub col: usize,
    /// Satırı yukarıdan aşağıya dikey geçen lane'ler.
    pub pass: Vec<usize>,
    /// Satırın üstünden gelip düğüme bağlanan lane'ler (`col` dahil olabilir).
    pub incoming: Vec<usize>,
    /// Düğümden satırın altına inen lane'ler; ilki ilk ebeveynin lane'i.
    pub outgoing: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
pub struct Layout {
    pub rows: Vec<Row>,
    /// Aynı anda kullanılan en fazla kolon sayısı (graph genişliği için).
    pub max_cols: usize,
}

pub fn layout<'a, T: PartialEq + Copy + 'a>(
    commits: impl IntoIterator<Item = (T, &'a [T])>,
) -> Layout {
    let mut lanes: Vec<Option<T>> = Vec::new();
    let mut out = Layout::default();
    // Bir önceki satırda biten kolonlar; bu satırda yeni bir hatta verilmez.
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
                let k = match lanes.iter().position(|l| *l == Some(*p)) {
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

/// İlk boş kolon; `blocked` içindekiler atlanır, gerekirse sağa yeni kolon açılır.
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
        // 3'ün lane'i (kolon 1) 2'de kapanır. Hemen alttaki uç 7 kolon 1'i almaz (kolon 2);
        // bir satır sonra gelen uç 8 alır.
        let l = run(&[(5, &[4, 3]), (3, &[2]), (4, &[2]), (2, &[1]), (7, &[1]), (8, &[1]), (1, &[])]);
        assert_eq!(l.rows[4].col, 2);
        assert_eq!(l.rows[5].col, 1);
    }

    #[test]
    fn unrelated_history_after_root_gets_its_own_column() {
        // 2 kök commit (ebeveyni yok); hemen altındaki 9 ilişkisiz bir geçmişin ucu.
        let l = run(&[(3, &[2]), (2, &[]), (9, &[8]), (8, &[])]);
        assert_eq!((l.rows[1].col, l.rows[2].col, l.rows[3].col), (0, 1, 1));
        assert_eq!(l.max_cols, 2);
    }
}
