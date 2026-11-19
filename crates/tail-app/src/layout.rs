//! The grid: a tree of splits whose leaves are panes showing one session.
//!
//! All rearranging (dropping a tab on a pane edge, swapping, closing)
//! is done here as pure tree edits, so it is unit-tested without a UI.

use serde::{Deserialize, Serialize};

use crate::session::{Session, SessionId};

pub type PaneId = u32;

/// `Row` places children left to right; `Column` top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    Row,
    Column,
}

/// Where a dragged session lands relative to a pane (or the whole grid).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropZone {
    Left,
    Right,
    Top,
    Bottom,
    /// Replace the pane content (swap if the session is already shown elsewhere).
    Center,
}

impl DropZone {
    fn axis(self) -> Option<Axis> {
        match self {
            DropZone::Left | DropZone::Right => Some(Axis::Row),
            DropZone::Top | DropZone::Bottom => Some(Axis::Column),
            DropZone::Center => None,
        }
    }
    fn before(self) -> bool {
        matches!(self, DropZone::Left | DropZone::Top)
    }

    /// Picks the zone for a pointer at `(x, y)` in a pane of size `(w, h)`:
    /// the outer quarter on each side splits, the middle replaces.
    pub fn from_point(x: f32, y: f32, w: f32, h: f32) -> DropZone {
        if w <= 0.0 || h <= 0.0 {
            return DropZone::Center;
        }
        let (fx, fy) = (x / w, y / h);
        let edge = 0.25;
        let d = [(fx, DropZone::Left), (1.0 - fx, DropZone::Right), (fy, DropZone::Top), (1.0 - fy, DropZone::Bottom)];
        let (dist, zone) = d.into_iter().fold((f32::MAX, DropZone::Center), |a, b| if b.0 < a.0 { b } else { a });
        if dist < edge { zone } else { DropZone::Center }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LayoutNode {
    Pane {
        id: PaneId,
        #[serde(default)]
        session: Option<SessionId>,
    },
    Split {
        axis: Axis,
        children: Vec<LayoutNode>,
        /// Relative sizes, one per child, summing to 1.
        sizes: Vec<f32>,
    },
}

impl Default for LayoutNode {
    fn default() -> Self {
        LayoutNode::Pane { id: 1, session: None }
    }
}

const MIN_FRACTION: f32 = 0.05;

impl LayoutNode {
    pub fn pane(id: PaneId, session: Option<SessionId>) -> LayoutNode {
        LayoutNode::Pane { id, session }
    }

    /// All panes in reading order.
    pub fn panes(&self) -> Vec<(PaneId, Option<&SessionId>)> {
        let mut v = Vec::new();
        self.walk(&mut |n| {
            if let LayoutNode::Pane { id, session } = n {
                v.push((*id, session.as_ref()));
            }
        });
        v
    }

    fn walk<'a>(&'a self, f: &mut impl FnMut(&'a LayoutNode)) {
        f(self);
        if let LayoutNode::Split { children, .. } = self {
            for c in children {
                c.walk(f);
            }
        }
    }

    pub fn pane_count(&self) -> usize {
        self.panes().len()
    }

    pub fn max_id(&self) -> PaneId {
        self.panes().iter().map(|p| p.0).max().unwrap_or(0)
    }

    pub fn pane_of(&self, session: &str) -> Option<PaneId> {
        self.panes().into_iter().find(|(_, s)| s.is_some_and(|s| s == session)).map(|p| p.0)
    }

    pub fn session_in(&self, pane: PaneId) -> Option<&SessionId> {
        self.panes().into_iter().find(|p| p.0 == pane).and_then(|p| p.1)
    }

    pub fn contains_pane(&self, pane: PaneId) -> bool {
        self.panes().iter().any(|p| p.0 == pane)
    }

    fn pane_mut(&mut self, pane: PaneId) -> Option<&mut Option<SessionId>> {
        match self {
            LayoutNode::Pane { id, session } => (*id == pane).then_some(session),
            LayoutNode::Split { children, .. } => children.iter_mut().find_map(|c| c.pane_mut(pane)),
        }
    }

    /// Shows `session` in `pane` (it is removed from any other pane first).
    pub fn set_session(&mut self, pane: PaneId, session: Option<SessionId>) {
        if let Some(s) = &session {
            self.clear_session(s);
        }
        if let Some(slot) = self.pane_mut(pane) {
            *slot = session;
        }
    }

    /// Removes a session from whichever pane shows it; the pane stays (empty).
    pub fn clear_session(&mut self, session: &str) {
        if let Some(p) = self.pane_of(session)
            && let Some(slot) = self.pane_mut(p)
        {
            *slot = None;
        }
    }

    /// Splits `target`, putting a new pane `new_id` showing `session` on the
    /// `zone` side. `Center` just replaces the content. Returns false if
    /// `target` does not exist.
    pub fn split_pane(&mut self, target: PaneId, zone: DropZone, new_id: PaneId, session: Option<SessionId>) -> bool {
        if !self.contains_pane(target) {
            return false;
        }
        let Some(axis) = zone.axis() else {
            self.set_session(target, session);
            return true;
        };
        if let Some(s) = &session {
            self.clear_session(s);
        }
        let new = LayoutNode::Pane { id: new_id, session };
        self.insert_beside(target, axis, zone.before(), new);
        true
    }

    fn insert_beside(&mut self, target: PaneId, axis: Axis, before: bool, new: LayoutNode) {
        // Prefer inserting into a parent split with the same axis (keeps the tree flat).
        if let LayoutNode::Split { axis: a, children, sizes } = self
            && *a == axis
            && let Some(i) = children.iter().position(|c| matches!(c, LayoutNode::Pane { id, .. } if *id == target))
        {
            let half = sizes[i] / 2.0;
            sizes[i] = half;
            let at = if before { i } else { i + 1 };
            children.insert(at, new);
            sizes.insert(at, half);
            return;
        }
        match self {
            LayoutNode::Pane { id, .. } if *id == target => {
                let old = std::mem::take(self);
                let children = if before { vec![new, old] } else { vec![old, new] };
                *self = LayoutNode::Split { axis, children, sizes: vec![0.5, 0.5] };
            }
            LayoutNode::Pane { .. } => {}
            LayoutNode::Split { children, .. } => {
                if let Some(c) = children.iter_mut().find(|c| c.contains_pane(target)) {
                    c.insert_beside(target, axis, before, new);
                }
            }
        }
    }

    /// Adds a pane along a whole edge of the grid.
    pub fn split_root(&mut self, zone: DropZone, new_id: PaneId, session: Option<SessionId>) {
        let Some(axis) = zone.axis() else { return };
        if let Some(s) = &session {
            self.clear_session(s);
        }
        let new = LayoutNode::Pane { id: new_id, session };
        if let LayoutNode::Split { axis: a, children, sizes } = self
            && *a == axis
        {
            let n = children.len() as f32;
            sizes.iter_mut().for_each(|s| *s *= n / (n + 1.0));
            let at = if zone.before() { 0 } else { children.len() };
            children.insert(at, new);
            sizes.insert(at, 1.0 / (n + 1.0));
            return;
        }
        let old = std::mem::take(self);
        let children = if zone.before() { vec![new, old] } else { vec![old, new] };
        *self = LayoutNode::Split { axis, children, sizes: vec![0.5, 0.5] };
    }

    /// Removes a pane; its space goes to its neighbours. The last pane cannot
    /// be removed (it is emptied instead).
    pub fn remove_pane(&mut self, pane: PaneId) {
        if let LayoutNode::Pane { id, session } = self {
            if *id == pane {
                *session = None;
            }
            return;
        }
        self.remove_inner(pane);
        self.collapse();
    }

    fn remove_inner(&mut self, pane: PaneId) -> bool {
        let LayoutNode::Split { children, sizes, .. } = self else { return false };
        if let Some(i) = children.iter().position(|c| matches!(c, LayoutNode::Pane { id, .. } if *id == pane)) {
            children.remove(i);
            let freed = sizes.remove(i);
            let total: f32 = sizes.iter().sum();
            if total > 0.0 {
                sizes.iter_mut().for_each(|s| *s += freed * (*s / total));
            }
            return true;
        }
        children.iter_mut().any(|c| c.remove_inner(pane))
    }

    /// Replaces single-child splits by their child and merges nested
    /// splits with the same axis.
    fn collapse(&mut self) {
        if let LayoutNode::Split { children, .. } = self {
            for c in children.iter_mut() {
                c.collapse();
            }
        }
        if let LayoutNode::Split { axis, children, sizes } = self {
            if children.len() == 1 {
                *self = children.pop().unwrap();
                return;
            }
            let mut nc = Vec::new();
            let mut ns = Vec::new();
            for (c, s) in children.drain(..).zip(sizes.drain(..)) {
                match c {
                    LayoutNode::Split { axis: a, children: gc, sizes: gs } if a == *axis => {
                        for (g, f) in gc.into_iter().zip(gs) {
                            nc.push(g);
                            ns.push(f * s);
                        }
                    }
                    other => {
                        nc.push(other);
                        ns.push(s);
                    }
                }
            }
            *children = nc;
            *sizes = ns;
        }
    }

    /// Moves `session` to `zone` of `target`, as when a tab is dropped there.
    /// If the session is already in a pane:
    /// * dropping on the centre of another pane swaps the two sessions;
    /// * dropping on an edge moves it (its old pane is removed).
    pub fn move_session(&mut self, session: &SessionId, target: PaneId, zone: DropZone, new_id: PaneId) {
        let from = self.pane_of(session);
        match (from, zone) {
            (Some(f), _) if f == target && (zone == DropZone::Center || self.pane_count() == 1) => {}
            (Some(f), DropZone::Center) => {
                let other = self.session_in(target).cloned();
                *self.pane_mut(target).unwrap() = Some(session.clone());
                *self.pane_mut(f).unwrap() = other;
            }
            (Some(f), _) => {
                if f == target {
                    // Splitting a pane with its own content: move it to a new
                    // pane on that side, leaving the original pane empty.
                    *self.pane_mut(f).unwrap() = None;
                    self.split_pane(target, zone, new_id, Some(session.clone()));
                } else {
                    self.remove_pane(f);
                    self.split_pane(target, zone, new_id, Some(session.clone()));
                }
            }
            (None, _) => {
                self.split_pane(target, zone, new_id, Some(session.clone()));
            }
        }
    }

    /// Sets the relative sizes of the split that directly contains `pane`'s
    /// ancestor at `path` (used when the user drags a divider).
    pub fn set_sizes_at(&mut self, path: &[usize], new_sizes: &[f32]) {
        let mut n = self;
        for &i in path {
            match n {
                LayoutNode::Split { children, .. } if i < children.len() => n = &mut children[i],
                _ => return,
            }
        }
        if let LayoutNode::Split { sizes, .. } = n
            && sizes.len() == new_sizes.len()
        {
            sizes.copy_from_slice(new_sizes);
            normalize_sizes(sizes);
        }
    }

    /// Merges children `ix` and `ix + 1` of the split at `path`: one of them
    /// (`keep_first` = the first) takes the other's place and size; the
    /// neighbours keep theirs. Returns false if there is no such split.
    pub fn merge_at(&mut self, path: &[usize], ix: usize, keep_first: bool) -> bool {
        let mut n = &mut *self;
        for &i in path {
            match n {
                LayoutNode::Split { children, .. } if i < children.len() => n = &mut children[i],
                _ => return false,
            }
        }
        let LayoutNode::Split { children, sizes, .. } = n else { return false };
        if ix + 1 >= children.len() || sizes.len() != children.len() {
            return false;
        }
        let (keep, gone) = if keep_first { (ix, ix + 1) } else { (ix + 1, ix) };
        sizes[keep] += sizes[gone];
        children.remove(gone);
        sizes.remove(gone);
        self.collapse();
        true
    }

    /// The cell index at fraction `frac` (0..1) along a split's children.
    pub fn child_at_fraction(sizes: &[f32], frac: f32) -> usize {
        let mut acc = 0.0;
        for (i, s) in sizes.iter().enumerate() {
            acc += s;
            if frac < acc {
                return i;
            }
        }
        sizes.len().saturating_sub(1)
    }

    /// Merges two cells that face each other across divider `ix` of the
    /// split at `path` when both sides are splits the other way with the same
    /// number of cells (two rows of columns, or two columns of rows): cell `k`
    /// of each side becomes one long pane (`keep_first` = keep the first
    /// side's pane), and the cells before and after it stay stacked as before.
    /// Example: rows [a|x] over [b|y], merging column 1 gives [a/b] | x.
    pub fn merge_across(&mut self, path: &[usize], ix: usize, k: usize, keep_first: bool) -> bool {
        let mut n = &mut *self;
        for &i in path {
            match n {
                LayoutNode::Split { children, .. } if i < children.len() => n = &mut children[i],
                _ => return false,
            }
        }
        let LayoutNode::Split { axis: outer, children, sizes } = n else { return false };
        let outer = *outer;
        if ix + 1 >= children.len() || sizes.len() != children.len() {
            return false;
        }
        let (LayoutNode::Split { axis: ta, children: tc, sizes: ts }, LayoutNode::Split { axis: ba, children: bc, sizes: bs }) = (children[ix].clone(), children[ix + 1].clone()) else { return false };
        if ta != ba || ta == outer || tc.len() != bc.len() || k >= tc.len() || ts.len() != tc.len() || bs.len() != bc.len() {
            return false;
        }
        if !matches!(tc[k], LayoutNode::Pane { .. }) || !matches!(bc[k], LayoutNode::Pane { .. }) {
            return false;
        }
        let inner = ta;
        let (first_size, second_size) = (sizes[ix], sizes[ix + 1]);
        let pair = first_size + second_size;
        // Cells `from..to` of both sides, still stacked the outer way.
        let group = |from: usize, to: usize| -> Option<(LayoutNode, f32)> {
            if from >= to {
                return None;
            }
            let side = |c: &[LayoutNode], s: &[f32]| {
                let mut sz = s[from..to].to_vec();
                normalize_sizes(&mut sz);
                LayoutNode::Split { axis: inner, children: c[from..to].to_vec(), sizes: sz }
            };
            let width = (ts[from..to].iter().sum::<f32>() + bs[from..to].iter().sum::<f32>()) / 2.0;
            let mut sz = vec![first_size, second_size];
            normalize_sizes(&mut sz);
            Some((LayoutNode::Split { axis: outer, children: vec![side(&tc, &ts), side(&bc, &bs)], sizes: sz }, width))
        };
        let mut new_children = Vec::new();
        let mut new_sizes = Vec::new();
        if let Some((g, w)) = group(0, k) {
            new_children.push(g);
            new_sizes.push(w);
        }
        new_children.push(if keep_first { tc[k].clone() } else { bc[k].clone() });
        new_sizes.push((ts[k] + bs[k]) / 2.0);
        if let Some((g, w)) = group(k + 1, tc.len()) {
            new_children.push(g);
            new_sizes.push(w);
        }
        normalize_sizes(&mut new_sizes);
        children.splice(ix..ix + 2, [LayoutNode::Split { axis: inner, children: new_children, sizes: new_sizes }]);
        sizes.splice(ix..ix + 2, [pair]);
        self.collapse();
        true
    }

    /// Repairs a tree loaded from disk: sizes, unique ids, collapsed splits,
    /// and drops sessions that are not in `known`.
    pub fn repair(&mut self, known: &[Session]) {
        let mut seen = std::collections::HashSet::new();
        let mut next = self.max_id() + 1;
        self.repair_inner(known, &mut seen, &mut next);
        // A session may appear in only one pane.
        self.dedupe_sessions(&mut std::collections::HashSet::new());
        self.collapse();
        if let LayoutNode::Split { children, .. } = self
            && children.is_empty()
        {
            *self = LayoutNode::default();
        }
    }

    fn repair_inner(&mut self, known: &[Session], seen: &mut std::collections::HashSet<PaneId>, next: &mut PaneId) {
        match self {
            LayoutNode::Pane { id, session } => {
                if !seen.insert(*id) {
                    *id = *next;
                    *next += 1;
                    seen.insert(*id);
                }
                if session.as_ref().is_some_and(|s| !known.iter().any(|k| &k.id == s)) {
                    *session = None;
                }
            }
            LayoutNode::Split { children, sizes, .. } => {
                sizes.resize(children.len(), 1.0);
                normalize_sizes(sizes);
                for c in children {
                    c.repair_inner(known, seen, next);
                }
            }
        }
    }

    fn dedupe_sessions(&mut self, shown: &mut std::collections::HashSet<SessionId>) {
        match self {
            LayoutNode::Pane { session, .. } => {
                if let Some(s) = session
                    && !shown.insert(s.clone())
                {
                    *session = None;
                }
            }
            LayoutNode::Split { children, .. } => children.iter_mut().for_each(|c| c.dedupe_sessions(shown)),
        }
    }

    // ------------------------------------------------------------ presets

    /// `n` panes side by side.
    pub fn columns(n: usize) -> LayoutNode {
        Self::even(Axis::Row, (1..=n.max(1) as PaneId).map(|i| LayoutNode::pane(i, None)).collect())
    }
    /// `n` panes stacked.
    pub fn rows(n: usize) -> LayoutNode {
        Self::even(Axis::Column, (1..=n.max(1) as PaneId).map(|i| LayoutNode::pane(i, None)).collect())
    }
    /// `r` x `c` grid.
    pub fn grid(r: usize, c: usize) -> LayoutNode {
        let mut id = 0;
        let rows = (0..r.max(1))
            .map(|_| {
                Self::even(
                    Axis::Row,
                    (0..c.max(1))
                        .map(|_| {
                            id += 1;
                            LayoutNode::pane(id, None)
                        })
                        .collect(),
                )
            })
            .collect();
        Self::even(Axis::Column, rows)
    }
    /// One large pane on the left, two stacked on the right.
    pub fn one_plus_two() -> LayoutNode {
        LayoutNode::Split { axis: Axis::Row, sizes: vec![0.6, 0.4], children: vec![LayoutNode::pane(1, None), Self::even(Axis::Column, vec![LayoutNode::pane(2, None), LayoutNode::pane(3, None)])] }
    }

    fn even(axis: Axis, children: Vec<LayoutNode>) -> LayoutNode {
        if children.len() == 1 {
            return children.into_iter().next().unwrap();
        }
        let n = children.len();
        LayoutNode::Split { axis, children, sizes: vec![1.0 / n as f32; n] }
    }

    // ------------------------------------------ rearranging existing panes

    /// Every divider back to equal shares; the arrangement stays.
    pub fn equalize(&mut self) {
        if let LayoutNode::Split { children, sizes, .. } = self {
            let n = children.len();
            *sizes = vec![1.0 / n as f32; n];
            children.iter_mut().for_each(|c| c.equalize());
        }
    }

    /// The existing panes (ids and tabs kept, in reading order) as `rows`.
    fn own_panes(&self) -> Vec<LayoutNode> {
        self.panes().into_iter().map(|(id, s)| LayoutNode::pane(id, s.cloned())).collect()
    }

    /// The existing panes side by side, equal widths.
    pub fn retile_columns(&mut self) {
        *self = Self::even(Axis::Row, self.own_panes());
    }

    /// The existing panes stacked, equal heights.
    pub fn retile_rows(&mut self) {
        *self = Self::even(Axis::Column, self.own_panes());
    }

    /// The existing panes as a near-square grid of equal rows, each row
    /// divided equally: 4 → 2 × 2, 5 → 3 + 2, 6 → 3 × 2, 7 → 3 + 2 + 2.
    pub fn retile_even(&mut self) {
        let mut panes = self.own_panes().into_iter();
        let n = panes.len();
        let cols = (1..=n).find(|c| c * c >= n).unwrap_or(1);
        let rows = n.div_ceil(cols);
        let (base, extra) = (n / rows, n % rows);
        let rows = (0..rows).map(|r| Self::even(Axis::Row, panes.by_ref().take(base + usize::from(r < extra)).collect())).collect();
        *self = Self::even(Axis::Column, rows);
    }

    /// Fills empty panes with `sessions` in order (used after applying a preset).
    pub fn fill_empty(&mut self, sessions: impl IntoIterator<Item = SessionId>) {
        let mut it = sessions.into_iter().filter(|s| self.pane_of(s).is_none()).collect::<Vec<_>>().into_iter();
        let empty: Vec<PaneId> = self.panes().into_iter().filter(|p| p.1.is_none()).map(|p| p.0).collect();
        for p in empty {
            match it.next() {
                Some(s) => *self.pane_mut(p).unwrap() = Some(s),
                None => break,
            }
        }
    }
}

fn normalize_sizes(sizes: &mut [f32]) {
    for s in sizes.iter_mut() {
        if !s.is_finite() || *s < MIN_FRACTION {
            *s = MIN_FRACTION;
        }
    }
    let total: f32 = sizes.iter().sum();
    sizes.iter_mut().for_each(|s| *s /= total);
}

/// A named grid saved by versions before 0.5 (the arrangement and its
/// sessions). Only read: migration and old export files turn these into
/// workspaces.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    pub name: String,
    pub sessions: Vec<Session>,
    pub layout: LayoutNode,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(x: &str) -> SessionId {
        x.to_string()
    }

    /// Panes per row of a layout made by `retile_even` (a single row or pane counts as one row).
    fn row_lens(l: &LayoutNode) -> Vec<usize> {
        match l {
            LayoutNode::Split { axis: Axis::Column, children, .. } => children.iter().map(|c| c.pane_count()).collect(),
            other => vec![other.pane_count()],
        }
    }

    fn uneven(n: usize) -> LayoutNode {
        // A chain of splits with uneven sizes: 1 | (2 / (3 | (4 / ...))).
        let mut l = LayoutNode::pane(1, Some(s("t1")));
        for i in 2..=n as PaneId {
            l.split_pane(i - 1, if i % 2 == 0 { DropZone::Right } else { DropZone::Bottom }, i, (i % 3 != 0).then(|| format!("t{i}")));
        }
        fn skew(l: &mut LayoutNode) {
            if let LayoutNode::Split { children, sizes, .. } = l {
                sizes[0] += 0.2;
                normalize_sizes(sizes);
                children.iter_mut().for_each(skew);
            }
        }
        skew(&mut l);
        l
    }

    fn all_equal(l: &LayoutNode) -> bool {
        match l {
            LayoutNode::Pane { .. } => true,
            LayoutNode::Split { children, sizes, .. } => sizes.len() == children.len() && sizes.iter().all(|x| (x - 1.0 / sizes.len() as f32).abs() < 1e-6) && children.iter().all(all_equal),
        }
    }

    #[test]
    fn retile_keeps_panes_and_tabs_and_makes_equal_cells() {
        for (n, rows) in [(1, vec![1]), (2, vec![2]), (3, vec![2, 1]), (4, vec![2, 2]), (5, vec![3, 2]), (6, vec![3, 3]), (7, vec![3, 2, 2]), (9, vec![3, 3, 3]), (10, vec![4, 3, 3])] {
            let before = uneven(n);
            let owned = |l: &LayoutNode| l.panes().into_iter().map(|(id, s)| (id, s.cloned())).collect::<Vec<_>>();

            let mut l = before.clone();
            l.retile_even();
            assert_eq!(row_lens(&l), rows, "{n} panes");
            assert_eq!(owned(&l), owned(&before), "{n} panes keep ids, tabs and order");
            assert!(all_equal(&l));

            let mut l = before.clone();
            l.retile_columns();
            assert_eq!(owned(&l), owned(&before));
            assert!(all_equal(&l));
            assert!(n == 1 || matches!(&l, LayoutNode::Split { axis: Axis::Row, children, .. } if children.len() == n));

            let mut l = before.clone();
            l.retile_rows();
            assert_eq!(owned(&l), owned(&before));
            assert!(n == 1 || matches!(&l, LayoutNode::Split { axis: Axis::Column, children, .. } if children.len() == n));
        }
    }

    #[test]
    fn equalize_resets_dividers_and_keeps_the_arrangement() {
        let before = uneven(6);
        assert!(!all_equal(&before));
        let mut l = before.clone();
        l.equalize();
        assert!(all_equal(&l));
        fn shape(l: &LayoutNode) -> String {
            match l {
                LayoutNode::Pane { id, session } => format!("{id}:{session:?}"),
                LayoutNode::Split { axis, children, .. } => format!("{axis:?}[{}]", children.iter().map(shape).collect::<Vec<_>>().join(",")),
            }
        }
        assert_eq!(shape(&l), shape(&before));
    }

    #[test]
    fn merge_across_turns_two_cells_into_one_long_pane() {
        // [a | x] over [b | y]  ->  merge the right column  ->  [a / b] | x
        let mut l = LayoutNode::pane(1, Some(s("a")));
        l.split_pane(1, DropZone::Bottom, 2, Some(s("b")));
        l.split_pane(1, DropZone::Right, 3, None);
        l.split_pane(2, DropZone::Right, 4, None);
        assert_eq!(l.pane_count(), 4);
        assert!(l.merge_across(&[], 0, 1, true));
        let LayoutNode::Split { axis: Axis::Row, children, sizes } = &l else { panic!("{l:?}") };
        assert_eq!(children.len(), 2);
        assert!(matches!(&children[0], LayoutNode::Split { axis: Axis::Column, children, .. } if children.len() == 2));
        assert_eq!(children[1], LayoutNode::pane(3, None));
        assert!((sizes.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert_eq!(l.panes().iter().map(|p| p.1.cloned()).collect::<Vec<_>>(), vec![Some(s("a")), Some(s("b")), None]);

        // Middle column of three: [a|x|c] over [b|y|d] -> [a/b] | y | [c/d]
        let mut l = LayoutNode::pane(1, Some(s("a")));
        l.split_pane(1, DropZone::Bottom, 2, Some(s("b")));
        l.split_pane(1, DropZone::Right, 3, Some(s("x")));
        l.split_pane(3, DropZone::Right, 5, Some(s("c")));
        l.split_pane(2, DropZone::Right, 4, Some(s("y")));
        l.split_pane(4, DropZone::Right, 6, Some(s("d")));
        assert!(l.merge_across(&[], 0, 1, false));
        assert_eq!(l.panes().iter().map(|p| p.1.cloned()).collect::<Vec<_>>(), vec![Some(s("a")), Some(s("b")), Some(s("y")), Some(s("c")), Some(s("d"))]);

        // Different shapes on both sides: refused.
        let mut l = LayoutNode::pane(1, None);
        l.split_pane(1, DropZone::Bottom, 2, None);
        l.split_pane(1, DropZone::Right, 3, None);
        assert!(!l.merge_across(&[], 0, 1, true));
    }

    #[test]
    fn merge_gives_the_space_to_the_neighbour_only() {
        let mut l = LayoutNode::pane(1, Some(s("a")));
        l.split_pane(1, DropZone::Right, 2, None);
        l.split_pane(2, DropZone::Right, 3, Some(s("c")));
        l.set_sizes_at(&[], &[0.2, 0.3, 0.5]);
        // Merge a|empty: a takes the empty pane's 30%, c keeps 50%.
        assert!(l.merge_at(&[], 0, true));
        let LayoutNode::Split { children, sizes, .. } = &l else { panic!() };
        assert_eq!(children.len(), 2);
        assert!((sizes[0] - 0.5).abs() < 1e-5 && (sizes[1] - 0.5).abs() < 1e-5, "{sizes:?}");
        // Merging the last two keeps the second one; the split collapses to one pane.
        assert!(l.merge_at(&[], 0, false));
        assert_eq!(l, LayoutNode::pane(3, Some(s("c"))));
        // Nothing to merge in a single pane.
        assert!(!l.merge_at(&[], 0, true));
    }

    #[test]
    fn split_and_flatten_same_axis() {
        let mut l = LayoutNode::pane(1, Some(s("a")));
        l.split_pane(1, DropZone::Right, 2, Some(s("b")));
        l.split_pane(2, DropZone::Right, 3, Some(s("c")));
        let LayoutNode::Split { axis, children, sizes } = &l else { panic!() };
        assert_eq!(*axis, Axis::Row);
        assert_eq!(children.len(), 3, "same-axis split is inserted into the parent");
        assert!((sizes.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        assert_eq!(l.panes().iter().map(|p| p.1.cloned()).collect::<Vec<_>>(), vec![Some(s("a")), Some(s("b")), Some(s("c"))]);
    }

    #[test]
    fn build_2x2_by_dragging_only() {
        // Acceptance check for phase 4: four tabs into a 2x2 grid by drops alone.
        let mut l = LayoutNode::pane(1, Some(s("a")));
        l.move_session(&s("b"), 1, DropZone::Right, 2);
        l.move_session(&s("c"), 1, DropZone::Bottom, 3);
        l.move_session(&s("d"), 2, DropZone::Bottom, 4);
        assert_eq!(l.pane_count(), 4);
        let LayoutNode::Split { axis: Axis::Row, children, .. } = &l else { panic!("{l:?}") };
        for c in children {
            assert!(matches!(c, LayoutNode::Split { axis: Axis::Column, children, .. } if children.len() == 2));
        }
    }

    #[test]
    fn center_drop_swaps_and_edge_drop_moves() {
        let mut l = LayoutNode::columns(2);
        l.fill_empty([s("a"), s("b")]);
        l.move_session(&s("a"), 2, DropZone::Center, 9);
        assert_eq!(l.session_in(1), Some(&s("b")));
        assert_eq!(l.session_in(2), Some(&s("a")));
        // Moving "b" to the bottom of pane 2 removes pane 1.
        l.move_session(&s("b"), 2, DropZone::Bottom, 3);
        assert_eq!(l.pane_count(), 2);
        let LayoutNode::Split { axis: Axis::Column, .. } = &l else { panic!("{l:?}") };
    }

    #[test]
    fn remove_collapses_and_last_pane_empties() {
        let mut l = LayoutNode::grid(2, 2);
        l.remove_pane(1);
        l.remove_pane(2);
        // First row gone entirely: what remains is the second row.
        let LayoutNode::Split { axis: Axis::Row, children, .. } = &l else { panic!("{l:?}") };
        assert_eq!(children.len(), 2);
        l.remove_pane(3);
        assert!(matches!(l, LayoutNode::Pane { id: 4, .. }));
        l.set_session(4, Some(s("x")));
        l.remove_pane(4);
        assert_eq!(l, LayoutNode::Pane { id: 4, session: None });
    }

    #[test]
    fn root_edges() {
        let mut l = LayoutNode::columns(2);
        l.split_root(DropZone::Bottom, 3, Some(s("z")));
        let LayoutNode::Split { axis: Axis::Column, children, .. } = &l else { panic!() };
        assert_eq!(children.len(), 2);
        assert_eq!(l.session_in(3), Some(&s("z")));
    }

    #[test]
    fn zone_from_point() {
        assert_eq!(DropZone::from_point(5.0, 50.0, 100.0, 100.0), DropZone::Left);
        assert_eq!(DropZone::from_point(95.0, 50.0, 100.0, 100.0), DropZone::Right);
        assert_eq!(DropZone::from_point(50.0, 3.0, 100.0, 100.0), DropZone::Top);
        assert_eq!(DropZone::from_point(50.0, 50.0, 100.0, 100.0), DropZone::Center);
    }

    #[test]
    fn repair_fixes_bad_input() {
        let json = r#"{"type":"split","axis":"row","sizes":[0.0],"children":[
            {"type":"pane","id":1,"session":"a"},{"type":"pane","id":1,"session":"a"},{"type":"pane","id":5,"session":"gone"}]}"#;
        let mut l: LayoutNode = serde_json::from_str(json).unwrap();
        let known = vec![Session::new(crate::session::SourceSpec::File { path: "x".into() })];
        let mut known = known;
        known[0].id = s("a");
        l.repair(&known);
        let panes = l.panes();
        assert_eq!(panes.len(), 3);
        let ids: std::collections::HashSet<_> = panes.iter().map(|p| p.0).collect();
        assert_eq!(ids.len(), 3, "ids made unique");
        assert_eq!(panes.iter().filter(|p| p.1.is_some()).count(), 1, "duplicate and unknown sessions cleared");
    }
}
