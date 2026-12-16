use super::{Box, RelBox};
use crate::model::json::{enum_from_json, enum_to_json};

/// Which screen edge a shelf is docked to.
///
/// In JSON it is the variant's name (`"Left"`); see [`crate::model::Json`] for what reading accepts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum Edge {
    /// Floating, not docked.
    #[default]
    None = 0,
    /// The left edge.
    Left = 1,
    /// The top edge.
    Top = 2,
    /// The right edge.
    Right = 3,
    /// The bottom edge.
    Bottom = 4,
}

impl Edge {
    /// Every value, in declaration (and numeric) order.
    pub const ALL: [Edge; 5] = [Edge::None, Edge::Left, Edge::Top, Edge::Right, Edge::Bottom];
    /// The JSON names, in the same order.
    pub const NAMES: [&'static str; 5] = ["None", "Left", "Top", "Right", "Bottom"];
}

enum_to_json!(Edge);
enum_from_json!(Edge);

/// The maths behind docking, rolling up, snapping and multi-monitor remapping (a C# static class: every
/// function is an associated function).
pub struct ShelfGeometry;

impl ShelfGeometry {
    /// True for the edges where a shelf rolls into a vertical tab.
    pub fn is_side(e: Edge) -> bool {
        matches!(e, Edge::Left | Edge::Right)
    }

    /// The rectangle a rolled-up shelf occupies. Top, bottom and floating shelves keep only their title bar
    /// (a bottom shelf keeps it at the bottom, so it opens upward); side shelves shrink to a tab against the edge.
    pub fn rolled(open: Box, edge: Edge, title_h: i32, tab_w: i32) -> Box {
        match edge {
            Edge::Bottom => Box::new(open.x, open.bottom().wrapping_sub(title_h), open.w, title_h),
            Edge::Left => Box::new(open.x, open.y, tab_w, open.h),
            Edge::Right => Box::new(open.right().wrapping_sub(tab_w), open.y, tab_w, open.h),
            _ => Box::new(open.x, open.y, open.w, title_h),
        }
    }

    /// The rectangle between `rolled` and `open` at progress `t` (0 rolled, 1 open).
    ///
    /// Edges round half to even (C#'s `Math.Round`); a NaN `t` gives an all-zero box, as in C#.
    pub fn lerp(rolled: Box, open: Box, t: f64) -> Box {
        let t = t.clamp(0.0, 1.0);
        let l = |a: i32, b: i32| (f64::from(a) + f64::from(b.wrapping_sub(a)) * t).round_ties_even() as i32;
        Box::from_ltrb(l(rolled.x, open.x), l(rolled.y, open.y), l(rolled.right(), open.right()), l(rolled.bottom(), open.bottom()))
    }

    /// The edge of `work` that `b` touches (within `dist`), or [`Edge::None`].
    pub fn near_edge(b: Box, work: Box, dist: i32) -> Edge {
        // The closest edge wins when a shelf sits in a corner.
        let abs = |v: i32| v.checked_abs().expect("Negating the minimum value of a twos complement number is invalid.");
        let cands = [
            (Edge::Left, abs(b.x.wrapping_sub(work.x))),
            (Edge::Top, abs(b.y.wrapping_sub(work.y))),
            (Edge::Right, abs(work.right().wrapping_sub(b.right()))),
            (Edge::Bottom, abs(work.bottom().wrapping_sub(b.bottom()))),
        ];
        let mut best = cands[0];
        for c in &cands[1..] {
            if c.1 < best.1 {
                best = *c;
            }
        }
        if best.1 <= dist { best.0 } else { Edge::None }
    }

    /// Puts the shelf flush against `edge`, keeping its size and its place along the edge.
    pub fn dock_to(b: Box, work: Box, edge: Edge) -> Box {
        let b = b.clamp_into(work);
        match edge {
            Edge::Left => Box { x: work.x, ..b },
            Edge::Right => Box { x: work.right().wrapping_sub(b.w), ..b },
            Edge::Top => Box { y: work.y, ..b },
            Edge::Bottom => Box { y: work.bottom().wrapping_sub(b.h), ..b },
            Edge::None => b,
        }
    }

    /// Snaps a box being moved to the work area's edges and to other shelves' edges within `dist`.
    /// Only the position changes.
    pub fn snap(b: Box, work: Box, others: &[Box], dist: i32) -> Box {
        let mut xs = vec![work.x, work.right().wrapping_sub(b.w)];
        let mut ys = vec![work.y, work.bottom().wrapping_sub(b.h)];
        for o in others {
            // Beside another shelf (its left or right edge), or lined up with it.
            xs.extend([o.right(), o.x.wrapping_sub(b.w), o.x, o.right().wrapping_sub(b.w)]);
            ys.extend([o.bottom(), o.y.wrapping_sub(b.h), o.y, o.bottom().wrapping_sub(b.h)]);
        }
        let x = Self::nearest(b.x, &xs, dist);
        let y = Self::nearest(b.y, &ys, dist);
        Box { x, y, ..b }
    }

    fn nearest(v: i32, cands: &[i32], dist: i32) -> i32 {
        let mut best = v;
        let mut best_d = dist.wrapping_add(1);
        for &c in cands {
            let d = c.wrapping_sub(v).checked_abs().expect("Negating the minimum value of a twos complement number is invalid.");
            if d < best_d {
                best = c;
                best_d = d;
            }
        }
        best
    }

    /// Docked shelves on the same edge sit side by side: moves `b` along its edge, to the nearest free gap,
    /// until it overlaps none of `same_edge`. Returns it unchanged if no gap fits. (C#'s `gap` defaulted to 0.)
    pub fn unstack(b: Box, edge: Edge, work: Box, same_edge: &[Box], gap: i32) -> Box {
        if edge == Edge::None || !same_edge.iter().any(|o| o.intersects(b)) {
            return b;
        }
        let vertical = Self::is_side(edge);
        let (start, end) = if vertical { (work.y, work.bottom()) } else { (work.x, work.right()) };
        let (len, pos) = if vertical { (b.h, b.y) } else { (b.w, b.x) };
        // Occupied spans along the edge, sorted.
        let mut spans: Vec<(i32, i32)> = same_edge
            .iter()
            .map(|o| {
                if vertical {
                    (o.y.wrapping_sub(gap), o.bottom().wrapping_add(gap))
                } else {
                    (o.x.wrapping_sub(gap), o.right().wrapping_add(gap))
                }
            })
            .collect();
        spans.sort_by_key(|s| s.0);
        spans.push((end, end));
        let mut best: Option<i32> = None;
        let mut cursor = start;
        let dist = |c: i32| i64::from(c).abs_diff(i64::from(pos));
        for (s, e) in spans {
            // A free run from cursor to s.
            if s.wrapping_sub(cursor) >= len {
                let cand = pos.clamp(cursor, s.wrapping_sub(len));
                if best.is_none_or(|bv| dist(cand) < dist(bv)) {
                    best = Some(cand);
                }
            }
            cursor = cursor.max(e);
        }
        match best {
            None => b,
            Some(v) if vertical => Box { y: v, ..b },
            Some(v) => Box { x: v, ..b },
        }
    }

    /// Moves each box (in order) down below any earlier box it overlaps, while it still fits in the work area,
    /// so imported fences never hide one another's icons.
    pub fn separate(boxes: &[Box], work: Box, gap: i32) -> Vec<Box> {
        let mut res: Vec<Box> = Vec::with_capacity(boxes.len());
        for &b0 in boxes {
            let mut b = b0;
            for _guard in 0..20 {
                // The lowest earlier box it overlaps (the first of equals); C# took an empty one as "none".
                let mut hit: Option<Box> = None;
                for o in res.iter().filter(|o| o.intersects(b)) {
                    if hit.is_none_or(|h| o.bottom() > h.bottom()) {
                        hit = Some(*o);
                    }
                }
                let Some(hit) = hit.filter(|h| !h.is_empty()) else { break };
                if hit.bottom().wrapping_add(gap).wrapping_add(b.h) > work.bottom() {
                    break;
                }
                b = Box { y: hit.bottom().wrapping_add(gap), ..b };
            }
            res.push(b);
        }
        res
    }

    /// The box as fractions of `work`.
    pub fn to_rel(b: Box, work: Box) -> RelBox {
        RelBox::new(
            f64::from(b.x.wrapping_sub(work.x)) / f64::from(work.w),
            f64::from(b.y.wrapping_sub(work.y)) / f64::from(work.h),
            f64::from(b.w) / f64::from(work.w),
            f64::from(b.h) / f64::from(work.h),
        )
    }

    /// Back to pixels on a (possibly different) work area, kept inside it.
    /// Rounds half to even; at least 1 pixel wide and high.
    pub fn from_rel(r: RelBox, work: Box) -> Box {
        let px = |f: f64, size: i32| (f * f64::from(size)).round_ties_even() as i32;
        let b = Box::new(
            work.x.wrapping_add(px(r.x, work.w)),
            work.y.wrapping_add(px(r.y, work.h)),
            px(r.w, work.w).max(1),
            px(r.h, work.h).max(1),
        );
        b.clamp_into(work)
    }
}
