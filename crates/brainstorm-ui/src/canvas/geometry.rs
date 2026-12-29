//! Plane maths, free of GTK so it can be tested.

use std::collections::HashMap;

/// Low enough for two expanded apps side by side to fit a small window.
pub const MIN_ZOOM: f64 = 0.25;
pub const MAX_ZOOM: f64 = 2.0;

pub type Point = (f64, f64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }
    pub fn center(&self) -> Point {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn contains(&self, p: Point) -> bool {
        p.0 >= self.x && p.0 <= self.x + self.w && p.1 >= self.y && p.1 <= self.y + self.h
    }
    pub fn inflate(&self, by: f64) -> Self {
        Self::new(
            self.x - by,
            self.y - by,
            self.w + 2.0 * by,
            self.h + 2.0 * by,
        )
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
    pub fn union(&self, o: &Rect) -> Self {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        let right = (self.x + self.w).max(o.x + o.w);
        let bottom = (self.y + self.h).max(o.y + o.h);
        Self::new(x, y, right - x, bottom - y)
    }
}

/// screen = plane * zoom + pan
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f64,
    pub pan: Point,
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: (0.0, 0.0),
        }
    }
}

impl View {
    /// A view from saved numbers, which may be out of range or not finite.
    pub fn sanitized(zoom: f64, pan: Point) -> Self {
        let finite = |v: f64, or: f64| if v.is_finite() { v } else { or };
        Self {
            zoom: finite(zoom, 1.0).clamp(MIN_ZOOM, MAX_ZOOM),
            pan: (finite(pan.0, 0.0), finite(pan.1, 0.0)),
        }
    }
    pub fn to_screen(self, p: Point) -> Point {
        (p.0 * self.zoom + self.pan.0, p.1 * self.zoom + self.pan.1)
    }
    pub fn to_plane(self, p: Point) -> Point {
        (
            (p.0 - self.pan.0) / self.zoom,
            (p.1 - self.pan.1) / self.zoom,
        )
    }
    /// The view that has `zoom` and shows the plane point `plane` at the screen point `screen`.
    pub fn anchored(zoom: f64, plane: Point, screen: Point) -> Self {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        Self {
            zoom,
            pan: (screen.0 - plane.0 * zoom, screen.1 - plane.1 * zoom),
        }
    }
    /// Changes the zoom while what is under `screen` stays there.
    pub fn zoomed_at(self, screen: Point, zoom: f64) -> Self {
        Self::anchored(zoom, self.to_plane(screen), screen)
    }
    /// Centres `bounds` in the viewport, zooming out as needed but never enlarging.
    pub fn fit(bounds: Rect, width: f64, height: f64, padding: f64) -> Self {
        let zoom = ((width - 2.0 * padding) / bounds.w.max(1.0))
            .min((height - 2.0 * padding) / bounds.h.max(1.0))
            .clamp(MIN_ZOOM, 1.0);
        Self::anchored(zoom, bounds.center(), (width / 2.0, height / 2.0))
    }
}

fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// What is on screen at one moment: the view, and where each block is drawn, in screen
/// coordinates.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub view: View,
    pub blocks: HashMap<String, Rect>,
}

impl Picture {
    /// Part of the way to `to`. A block that was not there before is in its place at once.
    pub fn towards(&self, to: &Picture, t: f64) -> Picture {
        if t >= 1.0 {
            return to.clone();
        }
        let between = |a: &Rect, b: &Rect| {
            Rect::new(
                mix(a.x, b.x, t),
                mix(a.y, b.y, t),
                mix(a.w, b.w, t),
                mix(a.h, b.h, t),
            )
        };
        Picture {
            view: View {
                zoom: mix(self.view.zoom, to.view.zoom, t),
                pan: lerp(self.view.pan, to.view.pan, t),
            },
            blocks: to
                .blocks
                .iter()
                .map(|(id, b)| {
                    let now = self.blocks.get(id).map_or(*b, |a| between(a, b));
                    (id.clone(), now)
                })
                .collect(),
        }
    }
}

/// Fast at first, settling at the end; `t` from 0 to 1.
pub fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// A quadratic Bézier curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve {
    pub from: Point,
    pub control: Point,
    pub to: Point,
}

fn lerp(a: Point, b: Point, t: f64) -> Point {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

impl Curve {
    pub fn at(&self, t: f64) -> Point {
        lerp(
            lerp(self.from, self.control, t),
            lerp(self.control, self.to, t),
            t,
        )
    }
    /// The part between two parameters.
    fn slice(&self, t0: f64, t1: f64) -> Curve {
        Curve {
            from: self.at(t0),
            control: lerp(
                lerp(self.from, self.control, t0),
                lerp(self.control, self.to, t0),
                t1,
            ),
            to: self.at(t1),
        }
    }
    /// Unit direction of travel at the end.
    pub fn end_direction(&self) -> Point {
        let (dx, dy) = (self.to.0 - self.control.0, self.to.1 - self.control.1);
        let len = dx.hypot(dy).max(1e-9);
        (dx / len, dy / len)
    }
    fn crosses(&self, r: &Rect) -> bool {
        (0..=32).any(|i| r.contains(self.at(f64::from(i) / 32.0)))
    }
}

/// Where the curve goes from inside `r` to outside, by bisection between `inside` and `outside`.
fn edge(c: &Curve, r: &Rect, mut inside: f64, mut outside: f64) -> f64 {
    for _ in 0..32 {
        let mid = (inside + outside) / 2.0;
        if r.contains(c.at(mid)) {
            inside = mid;
        } else {
            outside = mid;
        }
    }
    outside
}

/// The arrow from the edge of `from` to the edge of `to`, `gap` away from both. It bows by
/// `bow` pixels (of the control point) to the left of travel, so opposite arrows with the
/// same positive bow never meet; a negative bow goes to the right. It bows further, on the
/// same side, to get around `obstacles`. None when the blocks are too close for an arrow.
pub fn arrow(from: Rect, to: Rect, gap: f64, bow: f64, obstacles: &[Rect]) -> Option<Curve> {
    let (a, b) = (from.center(), to.center());
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx.hypot(dy);
    if len < 1.0 {
        return None;
    }
    let (from, to) = (from.inflate(gap), to.inflate(gap));
    if from.intersects(&to) {
        return None;
    }
    let make = |factor: f64| {
        let k = bow * factor / len;
        let full = Curve {
            from: a,
            control: ((a.0 + b.0) / 2.0 + dy * k, (a.1 + b.1) / 2.0 - dx * k),
            to: b,
        };
        let t0 = edge(&full, &from, 0.0, 1.0);
        let t1 = edge(&full, &to, 1.0, 0.0);
        (t1 - t0 > 0.02).then(|| full.slice(t0, t1))
    };
    [1.0, 2.0, 3.0, 4.0]
        .into_iter()
        .filter_map(make)
        .find(|c| !obstacles.iter().any(|o| c.crosses(&o.inflate(gap))))
        .or_else(|| make(1.0))
}

/// Top-left corners for the user (bottom centre) and the AIs (rows above, the middle of a
/// row a little higher), given their sizes. Coordinates are those of a viewport at zoom 1;
/// the result may be larger than it, and then needs `View::fit`.
pub fn default_positions(
    width: f64,
    height: f64,
    user: (f64, f64),
    ais: &[(f64, f64)],
) -> (Point, Vec<Point>) {
    const PER_ROW: usize = 4;
    const ROW_GAP: f64 = 90.0;
    let rows: Vec<&[(f64, f64)]> = ais.chunks(PER_ROW).collect();
    let tallest = |row: &[(f64, f64)]| row.iter().map(|s| s.1).fold(0.0, f64::max);
    let rows_height: f64 = rows.iter().map(|r| tallest(r) + ROW_GAP).sum::<f64>() - ROW_GAP;
    let block_w = ais.iter().map(|s| s.0).fold(user.0, f64::max);
    let columns = ais.len().clamp(1, PER_ROW) as f64;
    let step = ((width - 48.0) / columns).clamp(block_w + 72.0, block_w + 240.0);
    let user_gap = (height - rows_height.max(0.0) - user.1 - 96.0).clamp(96.0, 240.0);
    let arc = if ais.len() > 2 { 40.0 } else { 0.0 };
    let total = rows_height.max(0.0) + user_gap + user.1 + arc;
    let mut y = (height - total) / 2.0 + arc;
    let mut positions = Vec::with_capacity(ais.len());
    for row in &rows {
        let n = row.len() as f64;
        for (i, size) in row.iter().enumerate() {
            let offset = i as f64 - (n - 1.0) / 2.0;
            let edge = if n > 1.0 {
                offset.abs() / ((n - 1.0) / 2.0)
            } else {
                0.0
            };
            positions.push((
                width / 2.0 + offset * step - size.0 / 2.0,
                y - arc * (1.0 - edge),
            ));
        }
        y += tallest(row) + ROW_GAP;
    }
    let user_y = y - ROW_GAP + user_gap;
    ((width / 2.0 - user.0 / 2.0, user_y), positions)
}

/// Moves `r` to the right until it overlaps none of `taken`.
pub fn free_spot(mut r: Rect, taken: &[Rect]) -> Point {
    while let Some(o) = taken.iter().find(|o| o.intersects(&r)) {
        r.x = o.x + o.w + 24.0;
    }
    (r.x, r.y)
}

/// Space between blocks when one of them holds an app: room for the arrows between them.
const WIDE_GAP: f64 = 120.0;

/// The arrangement while some app is expanded: the AIs side by side in rows, tops
/// aligned (small blocks centred in their row), and the user below, centred.
pub fn expanded_positions(
    width: f64,
    height: f64,
    user: (f64, f64),
    ais: &[(f64, f64)],
) -> (Point, Vec<Point>) {
    const PER_ROW: usize = 4;
    let rows: Vec<&[(f64, f64)]> = ais.chunks(PER_ROW).collect();
    let tallest = |row: &[(f64, f64)]| row.iter().map(|s| s.1).fold(0.0, f64::max);
    let total = rows.iter().map(|r| tallest(r) + WIDE_GAP).sum::<f64>() + user.1;
    let mut y = (height - total) / 2.0;
    let mut positions = Vec::with_capacity(ais.len());
    for row in rows {
        let row_width = row.iter().map(|s| s.0).sum::<f64>() + WIDE_GAP * (row.len() as f64 - 1.0);
        let mut x = (width - row_width) / 2.0;
        for size in row {
            positions.push((x, y + (tallest(row) - size.1) / 2.0));
            x += size.0 + WIDE_GAP;
        }
        y += tallest(row) + WIDE_GAP;
    }
    ((width / 2.0 - user.0 / 2.0, y), positions)
}

/// Moves rectangles apart. They are taken in order: each one that overlaps an earlier one
/// (or is closer than `gap`) goes to the nearest free place; earlier ones never move.
pub fn separate(rects: &mut [Rect], gap: f64) {
    for i in 1..rects.len() {
        let (placed, rest) = rects.split_at_mut(i);
        let r = &mut rest[0];
        let free = |x: f64, y: f64| {
            let c = Rect::new(x, y, r.w, r.h).inflate(gap / 2.0 - 0.01);
            !placed.iter().any(|o| c.intersects(&o.inflate(gap / 2.0)))
        };
        if free(r.x, r.y) {
            continue;
        }
        // Somewhere free touches an edge of some placed block, on one axis or both.
        let xs: Vec<f64> = std::iter::once(r.x)
            .chain(
                placed
                    .iter()
                    .flat_map(|o| [o.x - gap - r.w, o.x + o.w + gap]),
            )
            .collect();
        let ys: Vec<f64> = std::iter::once(r.y)
            .chain(
                placed
                    .iter()
                    .flat_map(|o| [o.y - gap - r.h, o.y + o.h + gap]),
            )
            .collect();
        let best = xs
            .iter()
            .flat_map(|&x| ys.iter().map(move |&y| (x, y)))
            .filter(|&(x, y)| free(x, y))
            .min_by(|a, b| {
                let d = |p: &Point| (p.0 - r.x).hypot(p.1 - r.y);
                d(a).total_cmp(&d(b))
            });
        if let Some((x, y)) = best {
            (r.x, r.y) = (x, y);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point) -> bool {
        (a.0 - b.0).hypot(a.1 - b.1) < 1e-3
    }

    #[test]
    fn a_picture_glides_to_the_next() {
        let picture = |zoom, x, ids: &[&str]| Picture {
            view: View {
                zoom,
                pan: (x, 0.0),
            },
            blocks: ids
                .iter()
                .map(|id| (id.to_string(), Rect::new(x, 0.0, 100.0 * zoom, 50.0)))
                .collect(),
        };
        let (from, to) = (picture(1.0, 0.0, &["a"]), picture(0.5, 40.0, &["a", "b"]));
        let half = from.towards(&to, 0.5);
        assert_eq!(half.view.zoom, 0.75);
        assert_eq!(half.blocks["a"], Rect::new(20.0, 0.0, 75.0, 50.0));
        assert_eq!(half.blocks["b"], to.blocks["b"]);
        assert_eq!(from.towards(&to, 1.0), to);
        assert_eq!(
            (ease_out(0.0), ease_out(1.0), ease_out(9.0)),
            (0.0, 1.0, 1.0)
        );
        assert!(ease_out(0.5) > 0.5);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let view = View {
            zoom: 0.8,
            pan: (30.0, -12.0),
        };
        let pointer = (410.0, 233.0);
        for zoom in [0.1, 0.5, 1.3, 9.0] {
            let next = view.zoomed_at(pointer, zoom);
            assert!((MIN_ZOOM..=MAX_ZOOM).contains(&next.zoom));
            assert!(close(next.to_screen(view.to_plane(pointer)), pointer));
        }
    }

    #[test]
    fn fit_centres_and_shows_everything() {
        let bounds = Rect::new(-500.0, 100.0, 1400.0, 700.0);
        let view = View::fit(bounds, 800.0, 500.0, 24.0);
        assert!(close(view.to_screen(bounds.center()), (400.0, 250.0)));
        let a = view.to_screen((bounds.x, bounds.y));
        let b = view.to_screen((bounds.x + bounds.w, bounds.y + bounds.h));
        assert!(a.0 >= 23.9 && a.1 >= 23.9 && b.0 <= 776.1 && b.1 <= 476.1);
    }

    #[test]
    fn fit_never_enlarges_nor_passes_the_minimum() {
        let small = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(View::fit(small, 1280.0, 800.0, 24.0).zoom, 1.0);
        let huge = Rect::new(0.0, 0.0, 9000.0, 100.0);
        assert_eq!(View::fit(huge, 800.0, 500.0, 24.0).zoom, MIN_ZOOM);
    }

    #[test]
    fn saved_views_are_made_valid() {
        let view = View::sanitized(f64::NAN, (f64::INFINITY, 3.0));
        assert_eq!((view.zoom, view.pan), (1.0, (0.0, 3.0)));
        assert_eq!(View::sanitized(50.0, (0.0, 0.0)).zoom, MAX_ZOOM);
    }

    #[test]
    fn arrow_ends_sit_just_outside_the_blocks() {
        let a = Rect::new(0.0, 0.0, 200.0, 100.0);
        let b = Rect::new(500.0, 40.0, 200.0, 100.0);
        let c = arrow(a, b, 8.0, 60.0, &[]).unwrap();
        for (p, r) in [(c.from, a), (c.to, b)] {
            assert!(r.inflate(8.01).contains(p));
            assert!(!r.inflate(7.99).contains(p));
        }
        assert!(c.end_direction().0 > 0.0);
    }

    #[test]
    fn opposite_arrows_stay_apart() {
        let a = Rect::new(0.0, 0.0, 200.0, 100.0);
        for b in [
            Rect::new(280.0, 0.0, 200.0, 100.0),
            Rect::new(300.0, 250.0, 200.0, 100.0),
            Rect::new(0.0, 180.0, 200.0, 100.0),
        ] {
            let ab = arrow(a, b, 8.0, 60.0, &[]).unwrap();
            let ba = arrow(b, a, 8.0, 60.0, &[]).unwrap();
            for i in 0..=20 {
                let p = ab.at(f64::from(i) / 20.0);
                let nearest = (0..=400)
                    .map(|j| ba.at(f64::from(j) / 400.0))
                    .map(|q| (p.0 - q.0).hypot(p.1 - q.1))
                    .fold(f64::MAX, f64::min);
                assert!(nearest > 12.0, "{nearest} px apart near {p:?}");
            }
        }
    }

    #[test]
    fn arrows_go_around_a_block_in_the_way() {
        let a = Rect::new(0.0, 100.0, 200.0, 120.0);
        let mid = Rect::new(300.0, 100.0, 200.0, 120.0);
        let b = Rect::new(600.0, 100.0, 200.0, 120.0);
        let c = arrow(a, b, 8.0, 80.0, &[mid]).unwrap();
        assert!(!c.crosses(&mid));
    }

    #[test]
    fn no_arrow_between_overlapping_blocks() {
        let a = Rect::new(0.0, 0.0, 200.0, 100.0);
        assert_eq!(arrow(a, a, 8.0, 40.0, &[]), None);
        let b = Rect::new(50.0, 10.0, 200.0, 100.0);
        assert_eq!(arrow(a, b, 8.0, 40.0, &[]), None);
    }

    #[test]
    fn default_layout_has_the_user_below_and_no_overlaps() {
        for n in 0..10 {
            let sizes = vec![(220.0, 140.0); n];
            let (user, ais) = default_positions(1280.0, 800.0, (220.0, 100.0), &sizes);
            let mut rects = vec![Rect::new(user.0, user.1, 220.0, 100.0)];
            assert!((rects[0].center().0 - 640.0).abs() < 1e-9);
            for p in ais {
                assert!(p.1 + 140.0 < user.1);
                let r = Rect::new(p.0, p.1, 220.0, 140.0);
                assert!(!rects.iter().any(|o| o.intersects(&r)), "{n} AIs");
                rects.push(r);
            }
        }
    }

    #[test]
    fn free_spot_clears_taken_places() {
        let taken = [Rect::new(0.0, 0.0, 100.0, 100.0)];
        let p = free_spot(Rect::new(10.0, 10.0, 100.0, 100.0), &taken);
        assert!(!Rect::new(p.0, p.1, 100.0, 100.0).intersects(&taken[0]));
    }

    fn overlapping(rects: &[Rect]) -> bool {
        (0..rects.len()).any(|i| (0..i).any(|j| rects[i].intersects(&rects[j])))
    }

    #[test]
    fn expanded_layout_never_overlaps() {
        let (small, big) = ((224.0, 150.0), (976.0, 700.0));
        for ais in [[big, small], [small, big], [big, big]] {
            let (user, at) = expanded_positions(1280.0, 800.0, small, &ais);
            let mut rects = vec![Rect::new(user.0, user.1, small.0, small.1)];
            rects.extend(
                at.iter()
                    .zip(ais)
                    .map(|(p, s)| Rect::new(p.0, p.1, s.0, s.1)),
            );
            assert!(!overlapping(&rects), "{ais:?}");
            assert!(rects[1..].iter().all(|r| r.y + r.h < user.1));
        }
    }

    #[test]
    fn separate_moves_later_blocks_out_of_the_way() {
        let mut rects = [
            Rect::new(0.0, 0.0, 976.0, 700.0),
            Rect::new(400.0, 0.0, 976.0, 700.0),
            Rect::new(300.0, 500.0, 224.0, 150.0),
        ];
        let first = rects[0];
        separate(&mut rects, 24.0);
        assert_eq!(rects[0], first);
        assert!(!overlapping(&rects), "{rects:?}");
        let settled = rects;
        separate(&mut rects, 24.0);
        assert_eq!(rects, settled);
    }

    #[test]
    fn separate_leaves_clear_blocks_alone() {
        let mut rects = [
            Rect::new(0.0, 0.0, 100.0, 100.0),
            Rect::new(130.0, 0.0, 100.0, 100.0),
        ];
        let before = rects;
        separate(&mut rects, 24.0);
        assert_eq!(rects, before);
    }
}
