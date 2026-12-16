//! Docking, rolling, snapping and remapping geometry (the tests of the C# version, plus more).

use shelves_core::geometry::{Box, Edge, RelBox, ShelfGeometry};

const WORK: Box = Box::new(0, 0, 1920, 1040);
const OPEN: Box = Box::new(100, 200, 300, 400);

#[test]
fn rolled_keeps_the_side_against_the_edge() {
    let cases = [
        (Edge::None, 100, 200, 300, 32),
        (Edge::Top, 100, 200, 300, 32),
        (Edge::Bottom, 100, 568, 300, 32),
        (Edge::Left, 100, 200, 28, 400),
        (Edge::Right, 372, 200, 28, 400),
    ];
    for (e, x, y, w, h) in cases {
        assert_eq!(Box::new(x, y, w, h), ShelfGeometry::rolled(OPEN, e, 32, 28), "{e:?}");
    }
}

#[test]
fn lerp_runs_from_rolled_to_open() {
    let rolled = ShelfGeometry::rolled(OPEN, Edge::Right, 32, 28);
    assert_eq!(rolled, ShelfGeometry::lerp(rolled, OPEN, 0.0));
    assert_eq!(OPEN, ShelfGeometry::lerp(rolled, OPEN, 1.0));
    let mid = ShelfGeometry::lerp(rolled, OPEN, 0.5);
    assert_eq!(OPEN.right(), mid.right()); // a right-edge tab grows leftward
}

#[test]
fn near_edge_finds_the_touching_edge() {
    let cases = [(5, 300, Edge::Left), (1615, 300, Edge::Right), (800, 3, Edge::Top), (800, 636, Edge::Bottom), (800, 300, Edge::None)];
    for (x, y, expected) in cases {
        assert_eq!(expected, ShelfGeometry::near_edge(Box::new(x, y, 300, 400), WORK, 10), "{x},{y}");
    }
}

#[test]
fn dock_to_is_flush_and_keeps_position_along_the_edge() {
    assert_eq!(Box::new(1620, 200, 300, 400), ShelfGeometry::dock_to(OPEN, WORK, Edge::Right));
    assert_eq!(Box::new(100, 640, 300, 400), ShelfGeometry::dock_to(OPEN, WORK, Edge::Bottom));
    // Off the work area: pulled back in first.
    assert_eq!(Box::new(0, 0, 300, 400), ShelfGeometry::dock_to(Box::new(-50, -80, 300, 400), WORK, Edge::Left));
}

#[test]
fn snap_pulls_to_work_area_and_neighbours() {
    assert_eq!(Box::new(0, 0, 300, 400), ShelfGeometry::snap(Box::new(7, 6, 300, 400), WORK, &[], 10));
    let other = Box::new(500, 100, 200, 200);
    // Dropped just right of the other shelf: sits flush beside it, top aligned.
    assert_eq!(Box::new(700, 100, 300, 400), ShelfGeometry::snap(Box::new(706, 95, 300, 400), WORK, &[other], 10));
    assert_eq!(Box::new(900, 500, 300, 400), ShelfGeometry::snap(Box::new(900, 500, 300, 400), WORK, &[other], 10));
}

#[test]
fn unstack_slides_along_the_edge_to_a_free_gap() {
    let a = Box::new(0, 0, 300, 400);
    let moving = Box::new(0, 300, 300, 300); // overlaps a on the left edge
    let r = ShelfGeometry::unstack(moving, Edge::Left, WORK, &[a], 0);
    assert_eq!(400, r.y);
    assert!(!r.intersects(a));
    // Top edge: slides horizontally.
    let t = ShelfGeometry::unstack(Box::new(250, 0, 300, 200), Edge::Top, WORK, &[Box::new(0, 0, 400, 200)], 0);
    assert_eq!(400, t.x);
}

#[test]
fn unstack_leaves_it_when_nothing_fits() {
    let full = Box::new(0, 0, 300, 1040);
    let b = Box::new(0, 100, 300, 300);
    assert_eq!(b, ShelfGeometry::unstack(b, Edge::Left, WORK, &[full], 0));
}

#[test]
fn relative_boxes_survive_a_resolution_change() {
    let rel = ShelfGeometry::to_rel(Box::new(960, 520, 480, 260), WORK);
    let big = Box::new(0, 0, 3840, 2080);
    assert_eq!(Box::new(1920, 1040, 960, 520), ShelfGeometry::from_rel(rel, big));
    // A monitor to the left of the primary (negative origin).
    let left = Box::new(-1280, 0, 1280, 1024);
    let b = ShelfGeometry::from_rel(rel, left);
    assert!(b.x >= -1280 && b.right() <= 0);
}

#[test]
fn from_rel_keeps_the_shelf_on_screen() {
    assert_eq!(Box::new(1620, 0, 300, 400), ShelfGeometry::from_rel(RelBox::new(0.95, -0.1, 300.0 / 1920.0, 400.0 / 1040.0), WORK));
}

#[test]
fn separate_moves_an_overlapping_box_below() {
    let games = Box::new(1238, 0, 672, 580);
    let lower = Box::new(1622, 483, 288, 290);
    let r = ShelfGeometry::separate(&[games, lower], WORK, 6);
    assert_eq!(games, r[0]);
    assert_eq!(Box::new(1622, 586, 288, 290), r[1]);
    // No room below: left where it was.
    let tall = Box::new(1622, 483, 288, 500);
    assert_eq!(tall, ShelfGeometry::separate(&[games, tall], WORK, 6)[1]);
}

// ---- Beyond the C# tests: values checked against the C# version on .NET 10. ----

#[test]
fn rounding_is_half_to_even_like_math_round() {
    let rolled = Box::new(0, 0, 1, 1);
    let open = Box::new(1, 3, 6, 6);
    let cases = [
        (0.25, Box::new(0, 1, 2, 2)),
        (0.5, Box::new(0, 2, 4, 3)),
        (0.75, Box::new(1, 2, 5, 5)),
        (f64::NAN, Box::new(0, 0, 0, 0)),
        (-1.0, Box::new(0, 0, 1, 1)),
        (2.0, Box::new(1, 3, 6, 6)),
    ];
    for (t, expected) in cases {
        assert_eq!(expected, ShelfGeometry::lerp(rolled, open, t), "t = {t}");
    }
    let work = Box::new(0, 0, 3, 5);
    assert_eq!(Box::new(2, 2, 1, 1), ShelfGeometry::from_rel(RelBox::new(0.5, 0.5, 0.0001, f64::NAN), work));
    assert_eq!(Box::new(0, 0, 2, 2), ShelfGeometry::from_rel(RelBox::new(1.0 / 6.0, 0.5 / 5.0, 0.5, 0.5), work));
}

#[test]
fn box_members_match_the_record() {
    let b = Box::new(-3, 4, 7, 9);
    assert_eq!((4, 13, 0, 8, false), (b.right(), b.bottom(), b.center_x(), b.center_y(), b.is_empty()));
    assert_eq!(Box::from_ltrb(-3, 4, 4, 13), b);
    assert!(b.contains(-3, 4) && !b.contains(4, 4) && !b.contains(0, 13));
    assert_eq!(Box::new(-1, 1, 7, 9), b.offset(2, -3));
    assert_eq!(12, b.overlap(Box::new(0, 10, 100, 100)));
    assert_eq!(0, b.overlap(Box::new(4, 4, 1, 1)));
    assert!(Box::new(0, 0, 0, 5).is_empty());
    assert_eq!(Box::new(0, 0, 5, 5), Box::new(-10, -10, 50, 50).clamp_into(Box::new(0, 0, 5, 5)));
    assert_eq!(RelBox::new(f64::NAN, 0.0, 0.0, 0.0), RelBox::new(f64::NAN, -0.0, 0.0, 0.0));
}
