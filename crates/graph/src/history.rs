//! Commit kimliğiyle izlenen bağlantılar. Kolon numarası bir dal kimliği değildir.
//! Satırlar, çocukları ebeveynlerinden önce gelecek şekilde sıralanmıştır.

#[derive(Debug)]
pub struct History {
    // Eksik bir ebeveyn diğerlerinin sıra numarasını değiştirmemeli.
    parents: Vec<Vec<Option<usize>>>,
    children: Vec<Vec<(usize, usize)>>,
    pub tips: Vec<Option<usize>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Trace {
    pub merge: Option<usize>,
    pub tip: usize,
    pub base: Option<usize>,
    /// (Çocuk, ebeveyn sırası, ebeveyn). Sıra numarası çizimdeki çıkışı seçer.
    pub edges: Vec<(usize, usize, usize)>,
}

impl History {
    pub fn new(parents: Vec<Vec<Option<usize>>>, named: impl Fn(usize) -> bool) -> Self {
        let mut children = vec![Vec::new(); parents.len()];
        let mut tips = vec![None; parents.len()];
        for (child, ps) in parents.iter().enumerate() {
            for (slot, &parent) in ps.iter().enumerate() {
                if let Some(p) = parent {
                    debug_assert!(child < p);
                    children[p].push((child, slot));
                }
            }
        }
        // Ad yalnızca tek bir ilk-ebeveyn zincirinden taşınır. Çatalda tahmin yapma.
        for i in 0..parents.len() {
            if named(i) {
                tips[i] = Some(i);
            } else {
                let mut next = children[i].iter().filter(|(_, slot)| *slot == 0);
                if let Some(&(c, _)) = next.next() && next.next().is_none() {
                    tips[i] = tips[c];
                }
            }
        }
        Self { parents, children, tips }
    }

    /// Dalın gelecek yönünde, ilk kez yan ebeveyn olduğu merge'i bul.
    /// Tek bir yol kalmadığında ilişkisiz bir merge seçme.
    pub fn trace(&self, row: usize, source: Option<usize>) -> Option<Trace> {
        if let Some(slot) = source {
            return self.merged(row, slot);
        }
        let mut tip = row;
        loop {
            let children = &self.children[tip];
            if let Some(&(m, s)) = children.iter().rev().find(|(_, slot)| *slot > 0) {
                return self.merged(m, s);
            }
            match children.as_slice() {
                [(c, 0)] => tip = *c,
                _ => break,
            }
        }

        let mut edges = Vec::new();
        let mut i = tip;
        let mut base = None;
        while let Some(&Some(p)) = self.parents[i].first() {
            edges.push((i, 0, p));
            i = p;
            if self.children[i].iter().filter(|(_, s)| *s == 0).count() > 1 {
                base = Some(i);
                break;
            }
        }
        if base.is_none() && self.parents[i].is_empty() {
            base = Some(i);
        }
        Some(Trace { merge: None, tip, base, edges })
    }

    fn merged(&self, merge: usize, slot: usize) -> Option<Trace> {
        let tip = self.parents[merge].get(slot).copied().flatten()?;
        let target = self.parents[merge][0];
        let mut edges = vec![(merge, slot, tip)];
        // İki ebeveynden geriye doğru aynı geçişte ilerle. Topolojik sırada
        // her ikisinden de erişilen ilk commit bir ortak atadır. Dal üzerinde
        // başka merge'ler varsa gerçek ebeveyn kenarlarını geri izle.
        let mut marks = vec![0u8; self.parents.len()];
        let mut via = vec![None; self.parents.len()];
        marks[tip] = 1;
        if let Some(t) = target {
            marks[t] |= 2;
        }
        let mut base = None;
        let mut pending = 1 + usize::from(target.is_some() && target != Some(tip));
        for i in tip.min(target.unwrap_or(tip))..self.parents.len() {
            let bits = marks[i];
            if bits == 0 { continue; }
            if bits == 3 {
                base = Some(i);
                break;
            }
            pending -= 1;
            for (s, &parent) in self.parents[i].iter().enumerate() {
                let Some(p) = parent else { continue };
                if marks[p] == 0 { pending += 1; }
                if bits == 1 && (marks[p] & 1 == 0 || s == 0) {
                    via[p] = Some((i, s));
                }
                marks[p] |= bits;
            }
            if pending == 0 { break; }
        }
        if let Some(mut p) = base {
            while let Some((child, s)) = via[p] {
                edges.push((child, s, p));
                p = child;
            }
            edges[1..].reverse();
        } else {
            // Geçmişin sayfa sınırını ortak ata gibi gösterme.
            let mut i = tip;
            while let Some(&Some(p)) = self.parents[i].first() {
                edges.push((i, 0, p));
                i = p;
            }
        }
        Some(Trace { merge: Some(merge), tip, base, edges })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dag(parents: &[&[usize]]) -> History {
        History::new(parents.iter().map(|p| p.iter().copied().map(Some).collect()).collect(), |i| i == 0)
    }

    #[test]
    fn trace_is_the_same_from_the_merge_and_the_branch() {
        let h = dag(&[&[1, 3], &[2, 4], &[5], &[5], &[5], &[]]);
        let trace = h.trace(0, Some(1)).unwrap();
        assert_eq!(trace, h.trace(3, None).unwrap());
        assert_eq!(trace.edges, [(0, 1, 3), (3, 0, 5)]);
        assert_eq!(trace.base, Some(5));
        assert_eq!(h.tips[1], Some(0));
        assert_eq!(h.tips[5], None);
        assert_eq!(h.trace(4, None).unwrap().merge, Some(1));
    }

    #[test]
    fn traces_nested_and_octopus_merges_by_parent_number() {
        let h = dag(&[&[1, 2, 3], &[5], &[4, 5], &[6], &[6], &[6], &[]]);
        assert_eq!(h.trace(0, Some(1)).unwrap().edges, [(0, 1, 2), (2, 1, 5)]);
        assert_eq!(h.trace(0, Some(2)).unwrap().edges, [(0, 2, 3), (3, 0, 6)]);
        assert_eq!(h.trace(2, Some(1)).unwrap().base, Some(6));
    }

    #[test]
    fn fork_without_merge_and_incomplete_history() {
        let h = dag(&[&[2], &[3], &[4], &[4], &[]]);
        let t = h.trace(3, None).unwrap();
        assert_eq!((t.merge, t.tip, t.base), (None, 1, Some(4)));
        let h = History::new(vec![vec![None, Some(1), None], vec![None]], |_| false);
        assert_eq!(h.trace(0, Some(1)).unwrap().base, None);
        assert_eq!(h.trace(0, Some(2)), None);
    }
}
