//! Blocks, lines and Powerline marks as shapes that fill their cells to whole device pixels: the
//! glyphs of a font leave gaps in a picture or a frame.

use gpui_kit::{
    BorderStyle, Bounds, Corners, Edges, Hsla, Path, Pixels, Point, Size, Window, fill, point, px,
    quad, transparent_black,
};

/// The character of a cell when it is drawn as a shape.
pub(super) fn drawn(text: &str) -> Option<char> {
    let mut all = text.chars();
    let c = all.next()?;
    let known = matches!(c, '\u{2500}'..='\u{259f}' | '\u{e0b0}'..='\u{e0b3}');
    (known && all.next().is_none()).then_some(c)
}

/// The grounds and the shapes of a screen, by row and column.
#[derive(Default)]
pub(super) struct Fills {
    /// With the columns it ends before.
    grounds: Vec<(usize, usize, usize, Hsla)>,
    shapes: Vec<(usize, usize, char, Hsla)>,
}

impl Fills {
    pub(super) fn ground(&mut self, row: usize, col: usize, cells: usize, color: Hsla) {
        match self.grounds.last_mut() {
            Some((r, _, end, c)) if (*r, *end, *c) == (row, col, color) => *end += cells,
            _ => self.grounds.push((row, col, col + cells, color)),
        }
    }

    pub(super) fn shape(&mut self, row: usize, col: usize, c: char, color: Hsla) {
        self.shapes.push((row, col, c, color));
    }

    pub(super) fn paint(&self, origin: Point<Pixels>, cell: Size<Pixels>, window: &mut Window) {
        let scale = window.scale_factor();
        let grid = Grid {
            origin: origin.map(|at| f32::from(at) * scale),
            cell: cell.map(|side| f32::from(side) * scale),
        };
        let out = self.layout(&grid);
        let at = |x: f32, y: f32| point(px(x / scale), px(y / scale));
        let bounds = |b: Rect| {
            Bounds::from_corners(at(b.x0 as f32, b.y0 as f32), at(b.x1 as f32, b.y1 as f32))
        };
        for (b, color) in out.grounds.into_iter().chain(out.boxes) {
            window.paint_quad(fill(bounds(b), color));
        }
        let stroke = px(grid.stroke() as f32 / scale);
        let radius = cell.width.min(cell.height) / 2.;
        for (b, right, down, color) in out.bends {
            let on = |side: bool, value: Pixels| if side { value } else { px(0.) };
            let corners = Corners {
                top_left: on(right && down, radius),
                top_right: on(!right && down, radius),
                bottom_right: on(!right && !down, radius),
                bottom_left: on(right && !down, radius),
            };
            let edges = Edges {
                top: on(down, stroke),
                right: on(!right, stroke),
                bottom: on(!down, stroke),
                left: on(right, stroke),
            };
            let style = BorderStyle::Solid;
            window.paint_quad(quad(
                bounds(b),
                corners,
                transparent_black(),
                edges,
                color,
                style,
            ));
        }
        for (slants, color) in out.slants {
            let mut path = Path::new(at(slants[0][0].0, slants[0][0].1));
            for [a, b, c, d] in slants.iter().map(|s| s.map(|(x, y)| at(x, y))) {
                let inside = point(0., 1.);
                path.push_triangle((a, b, c), (inside, inside, inside));
                path.push_triangle((a, c, d), (inside, inside, inside));
            }
            window.paint_path(path, color);
        }
    }

    fn layout(&self, grid: &Grid) -> Layout {
        let mut out = Layout::default();
        for &(row, from, to, color) in &self.grounds {
            let end = grid.cell(row, to);
            let b = grid.cell(row, from);
            out.grounds.push((Rect { x1: end.x0, ..b }, color));
        }
        for &(row, col, c, color) in &self.shapes {
            let at = grid.cell(row, col);
            let (w, h) = (at.x1 - at.x0, at.y1 - at.y0);
            match shape(c, w, h, grid.stroke()) {
                Shape::Boxes(boxes) => {
                    for b in boxes {
                        out.add(b.moved(at.x0, at.y0), color);
                    }
                }
                Shape::Shade(part) => out.add(at, color.opacity(part)),
                Shape::Bend(b, right, down) => {
                    out.bends.push((b.moved(at.x0, at.y0), right, down, color));
                }
                Shape::Slants(slants) => {
                    let (x0, y0) = (at.x0 as f32, at.y0 as f32);
                    let slants = (slants.into_iter()).map(|s| s.map(|(x, y)| (x + x0, y + y0)));
                    match out.slants.last_mut() {
                        Some((all, c)) if *c == color => all.extend(slants),
                        _ => out.slants.push((slants.collect(), color)),
                    }
                }
            }
        }
        out
    }
}

/// The cells of a screen in device pixels.
struct Grid {
    origin: Point<f32>,
    cell: Size<f32>,
}

impl Grid {
    /// Neighbours share their edges, so a cell may be a pixel wider or taller than the next.
    fn cell(&self, row: usize, col: usize) -> Rect {
        let x = |n: usize| (self.origin.x + self.cell.width * n as f32).round() as i32;
        let y = |n: usize| (self.origin.y + self.cell.height * n as f32).round() as i32;
        Rect {
            x0: x(col),
            y0: y(row),
            x1: x(col + 1),
            y1: y(row + 1),
        }
    }

    /// How thick a light line is.
    fn stroke(&self) -> i32 {
        (self.cell.height / 14.).round().max(1.) as i32
    }
}

type Quad = [(f32, f32); 4];

/// What is painted, in device pixels.
#[derive(Default)]
struct Layout {
    grounds: Vec<(Rect, Hsla)>,
    boxes: Vec<(Rect, Hsla)>,
    bends: Vec<(Rect, bool, bool, Hsla)>,
    slants: Vec<(Vec<Quad>, Hsla)>,
}

impl Layout {
    /// Adds a box, or lengthens the one of the cell before; a cell has eight at most.
    fn add(&mut self, b: Rect, color: Hsla) {
        let mut near = self.boxes.iter_mut().rev().take(16);
        match near.find(|(a, c)| (a.x1, a.y0, a.y1, *c) == (b.x0, b.y0, b.y1, color)) {
            Some((a, _)) => a.x1 = b.x1,
            None => self.boxes.push((b, color)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

impl Rect {
    fn moved(self, x: i32, y: i32) -> Self {
        Self {
            x0: self.x0 + x,
            y0: self.y0 + y,
            x1: self.x1 + x,
            y1: self.y1 + y,
        }
    }
}

/// The same area in boxes that do not overlap: a see-through color is darker where they do.
fn disjoint(boxes: &[Rect]) -> Vec<Rect> {
    let mut ys: Vec<i32> = boxes.iter().flat_map(|b| [b.y0, b.y1]).collect();
    ys.sort_unstable();
    ys.dedup();
    let mut out: Vec<Rect> = Vec::new();
    for band in ys.windows(2) {
        let (y0, y1) = (band[0], band[1]);
        let over = boxes.iter().filter(|b| b.y0 <= y0 && b.y1 >= y1);
        let mut spans: Vec<_> = over.map(|b| (b.x0, b.x1)).collect();
        spans.sort_unstable();
        spans.dedup_by(|b, a| {
            let joins = b.0 <= a.1;
            if joins {
                a.1 = a.1.max(b.1);
            }
            joins
        });
        for (x0, x1) in spans {
            match (out.iter_mut()).find(|b| (b.x0, b.x1, b.y1) == (x0, x1, y0)) {
                Some(b) => b.y1 = y1,
                None => out.push(Rect { x0, y0, x1, y1 }),
            }
        }
    }
    out
}

/// A character in a cell whose corner is at zero.
enum Shape {
    Boxes(Vec<Rect>),
    /// The whole cell in a part of the color.
    Shade(f32),
    /// A rounded corner that goes on to the right or the left, and down or up.
    Bend(Rect, bool, bool),
    Slants(Vec<Quad>),
}

fn shape(c: char, w: i32, h: i32, stroke: i32) -> Shape {
    let n = c as usize;
    let (x, y) = (Strokes::new(w, stroke), Strokes::new(h, stroke));
    let rect = |x0, y0, x1, y1| Rect { x0, y0, x1, y1 };
    let one = |x0, y0, x1, y1| Shape::Boxes(vec![rect(x0, y0, x1, y1)]);
    match n {
        0x2504..=0x250b | 0x254c..=0x254f => dashes(n, &x, &y),
        0x256d..=0x2570 => {
            let (right, down) = (matches!(n, 0x256d | 0x2570), n < 0x256f);
            let b = Rect {
                x0: if right { x.light.0 } else { 0 },
                y0: if down { y.light.0 } else { 0 },
                x1: if right { w } else { x.light.1 },
                y1: if down { h } else { y.light.1 },
            };
            Shape::Bend(b, right, down)
        }
        0x2571..=0x2573 => diagonals(n, w as f32, h as f32, stroke as f32),
        0x2500..=0x257f => lines(LINES[n - 0x2500], &x, &y),
        0x2580 => one(0, 0, w, eighths(h, 4)),
        0x2581..=0x2588 => one(0, eighths(h, 0x2588 - n), w, h),
        0x2589..=0x258f => one(0, 0, eighths(w, 0x2590 - n), h),
        0x2590 => one(eighths(w, 4), 0, w, h),
        0x2591..=0x2593 => Shape::Shade((n - 0x2590) as f32 / 4.),
        0x2594 => one(0, 0, w, eighths(h, 1)),
        0x2595 => one(eighths(w, 7), 0, w, h),
        0x2596..=0x259f => {
            let (x, y) = (eighths(w, 4), eighths(h, 4));
            let quarters = [
                rect(0, 0, x, y),
                rect(x, 0, w, y),
                rect(0, y, x, h),
                rect(x, y, w, h),
            ];
            let on = QUARTERS[n - 0x2596];
            let taken = (0..4).filter(|i| on >> i & 1 == 1).map(|i| quarters[i]);
            let boxes: Vec<_> = taken.collect();
            Shape::Boxes(disjoint(&boxes))
        }
        _ => powerline(n, w as f32, h as f32, stroke as f32),
    }
}

/// `n` eighths of a side, under 8; never at an end unless it is 0.
fn eighths(side: i32, n: usize) -> i32 {
    match n {
        0 => 0,
        _ => ((side as f32 * n as f32 / 8.).round() as i32).clamp(1, (side - 1).max(1)),
    }
}

/// The quarters of U+2596–259F as bits: upper left, upper right, lower left, lower right.
const QUARTERS: [u8; 10] = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14];

const LIGHT: u16 = 1;
const HEAVY: u16 = 2;
const DOUBLE: u16 = 3;

/// What goes up, right, down and left from the middle of U+2500–257F, a digit for each: none, light,
/// heavy, double.
#[rustfmt::skip]
const LINES: [u16; 128] = [
    0x0101, 0x0202, 0x1010, 0x2020, 0x0000, 0x0000, 0x0000, 0x0000,
    0x0000, 0x0000, 0x0000, 0x0000, 0x0110, 0x0210, 0x0120, 0x0220,
    0x0011, 0x0012, 0x0021, 0x0022, 0x1100, 0x1200, 0x2100, 0x2200,
    0x1001, 0x1002, 0x2001, 0x2002, 0x1110, 0x1210, 0x2110, 0x1120,
    0x2120, 0x2210, 0x1220, 0x2220, 0x1011, 0x1012, 0x2011, 0x1021,
    0x2021, 0x2012, 0x1022, 0x2022, 0x0111, 0x0112, 0x0211, 0x0212,
    0x0121, 0x0122, 0x0221, 0x0222, 0x1101, 0x1102, 0x1201, 0x1202,
    0x2101, 0x2102, 0x2201, 0x2202, 0x1111, 0x1112, 0x1211, 0x1212,
    0x2111, 0x1121, 0x2121, 0x2112, 0x2211, 0x1122, 0x1221, 0x2212,
    0x1222, 0x2122, 0x2221, 0x2222, 0x0000, 0x0000, 0x0000, 0x0000,
    0x0303, 0x3030, 0x0310, 0x0130, 0x0330, 0x0013, 0x0031, 0x0033,
    0x1300, 0x3100, 0x3300, 0x1003, 0x3001, 0x3003, 0x1310, 0x3130,
    0x3330, 0x1013, 0x3031, 0x3033, 0x0313, 0x0131, 0x0333, 0x1303,
    0x3101, 0x3303, 0x1313, 0x3131, 0x3333, 0x0000, 0x0000, 0x0000,
    0x0000, 0x0000, 0x0000, 0x0000, 0x0001, 0x1000, 0x0100, 0x0010,
    0x0002, 0x2000, 0x0200, 0x0020, 0x0201, 0x1020, 0x0102, 0x2010,
];

/// Where lines lie across a side of a cell: from and to.
struct Strokes {
    side: i32,
    light: (i32, i32),
    heavy: (i32, i32),
    /// Both lines of a double one, the gap between them where a light one would be.
    double: (i32, i32),
}

impl Strokes {
    fn new(side: i32, stroke: i32) -> Self {
        let middle = |thick: i32| {
            let from = (side - thick).div_euclid(2);
            (from, from + thick)
        };
        let light = middle(stroke);
        Self {
            side,
            light,
            heavy: middle(2 * stroke),
            double: (light.0 - stroke, light.1 + stroke),
        }
    }

    /// Seen from the other end.
    fn turned(&self) -> Self {
        let turn = |(from, to)| (self.side - to, self.side - from);
        Self {
            side: self.side,
            light: turn(self.light),
            heavy: turn(self.heavy),
            double: turn(self.double),
        }
    }
}

fn lines(arms: u16, x: &Strokes, y: &Strokes) -> Shape {
    let [up, right, down, left] = [12, 8, 4, 0].map(|digit| arms >> digit & 0xf);
    let (w, h, beside, over) = (x.side, y.side, [left, right], [up, down]);
    let rect = |(x0, x1), (y0, y1)| Rect { x0, y0, x1, y1 };
    let mut boxes = Vec::new();
    boxes.extend(arm(up, down, beside, y, x).map(|(at, end)| rect(at, (0, end))));
    boxes.extend(arm(down, up, beside, &y.turned(), x).map(|(at, end)| rect(at, (h - end, h))));
    boxes.extend(arm(left, right, over, x, y).map(|(at, end)| rect((0, end), at)));
    boxes.extend(arm(right, left, over, &x.turned(), y).map(|(at, end)| rect((w - end, w), at)));
    Shape::Boxes(disjoint(&boxes))
}

/// The lines of one arm: where each lies `across`, and where it stops on its way from the edge
/// `along` the arm, so that it closes the corners with the arms at its `sides` and leaves the gaps of
/// double ones open.
fn arm(
    kind: u16,
    opposite: u16,
    sides: [u16; 2],
    along: &Strokes,
    across: &Strokes,
) -> impl Iterator<Item = ((i32, i32), i32)> + use<> {
    let stop = if sides.contains(&HEAVY) {
        along.heavy.1
    } else if sides[0] == sides[1] && sides[0] != 0 && kind != opposite {
        along.light.0
    } else if sides.contains(&DOUBLE) {
        along.double.1
    } else {
        along.light.1
    };
    let gap = along.light.0;
    let inner = |side| if side == DOUBLE { gap } else { stop };
    let (first, second) = match kind {
        LIGHT => (Some((across.light, stop)), None),
        HEAVY => (Some((across.heavy, stop)), None),
        DOUBLE => (
            Some(((across.double.0, across.light.0), inner(sides[0]))),
            Some(((across.light.1, across.double.1), inner(sides[1]))),
        ),
        _ => (None, None),
    };
    first.into_iter().chain(second)
}

/// U+2504–250B and U+254C–254F: three, four or two to a cell, light and heavy, across and upright.
fn dashes(n: usize, x: &Strokes, y: &Strokes) -> Shape {
    let count = match n {
        0x2504..=0x2507 => 3,
        0x2508..=0x250b => 4,
        _ => 2,
    };
    let is_upright = n & 2 == 2;
    let (along, across) = if is_upright { (y, x) } else { (x, y) };
    let (from, to) = if n & 1 == 1 {
        across.heavy
    } else {
        across.light
    };
    let gap = (along.side / (3 * count)).max(1);
    let dash = |i: i32| {
        let start = along.side * i / count;
        let end = (along.side * (i + 1) / count - gap).max(start + 1);
        match is_upright {
            true => Rect {
                x0: from,
                y0: start,
                x1: to,
                y1: end,
            },
            false => Rect {
                x0: start,
                y0: from,
                x1: end,
                y1: to,
            },
        }
    };
    Shape::Boxes((0..count).map(dash).collect())
}

/// U+2571–2573, from corner to corner; the ends are cut upright to meet those of the next cell.
fn diagonals(n: usize, w: f32, h: f32, stroke: f32) -> Shape {
    let half = stroke / 2. * w.hypot(h) / w;
    let rising = [(0., h - half), (0., h + half), (w, half), (w, -half)];
    let falling = rising.map(|(x, y)| (x, h - y));
    Shape::Slants(match n {
        0x2571 => vec![rising],
        0x2572 => vec![falling],
        _ => {
            let (x, y) = (w / 2., h / 2.);
            let left = [
                (0., -half),
                (x, y - half),
                (x - half * w / h, y),
                (0., half),
            ];
            vec![rising, left, left.map(|(x, y)| (w - x, h - y))]
        }
    })
}

/// U+E0B0–E0B3: full and thin, with the tip at the right and then at the left.
fn powerline(n: usize, w: f32, h: f32, stroke: f32) -> Shape {
    let tip = h / 2.;
    let parts = if n % 2 == 0 {
        vec![[(0., 0.), (w, tip), (0., h), (0., tip)]]
    } else {
        let wide = stroke * w.hypot(tip) / tip;
        let upper = [(0., 0.), (wide, 0.), (w, tip), (w - wide, tip)];
        vec![upper, upper.map(|(x, y)| (x, h - y))]
    };
    let to_left = |s: Quad| s.map(|(x, y)| (w - x, y));
    Shape::Slants(match n {
        0xe0b0 | 0xe0b1 => parts,
        _ => parts.into_iter().map(to_left).collect(),
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use gpui_kit::{point, size, white};

    use super::*;

    /// A terminal with 13 px text at the scales of screens, not at a whole pixel.
    fn grids() -> [Grid; 5] {
        [1., 1.25, 1.5, 1.75, 2.].map(|scale| Grid {
            origin: point(263.4 * scale, 57.2 * scale),
            cell: size(7.8 * scale, 18. * scale),
        })
    }

    fn all() -> impl Iterator<Item = char> {
        ('\u{2500}'..='\u{259f}').chain('\u{e0b0}'..='\u{e0b3}')
    }

    fn layout(rows: &[&str], grid: &Grid) -> Layout {
        let mut fills = Fills::default();
        for (row, text) in rows.iter().enumerate() {
            for (col, c) in text.chars().enumerate() {
                fills.shape(row, col, c, white());
            }
        }
        fills.layout(grid)
    }

    /// How often each pixel is painted; the two lines of a bend without its curve.
    fn painted(out: &Layout, stroke: i32) -> BTreeMap<(i32, i32), u32> {
        let boxes = out.grounds.iter().chain(&out.boxes);
        let mut all: Vec<Rect> = boxes.map(|(b, _)| *b).collect();
        for &(b, right, down, _) in &out.bends {
            let upright = match right {
                true => Rect {
                    x1: b.x0 + stroke,
                    ..b
                },
                false => Rect {
                    x0: b.x1 - stroke,
                    ..b
                },
            };
            let level = match down {
                true => Rect {
                    y1: b.y0 + stroke,
                    ..b
                },
                false => Rect {
                    y0: b.y1 - stroke,
                    ..b
                },
            };
            all.extend(disjoint(&[upright, level]));
        }
        let mut pixels = BTreeMap::new();
        for b in all {
            for y in b.y0..b.y1 {
                for x in b.x0..b.x1 {
                    *pixels.entry((x, y)).or_default() += 1;
                }
            }
        }
        pixels
    }

    #[test]
    fn every_character_has_a_shape_inside_its_cell() {
        for grid in grids() {
            let cell = grid.cell(0, 0);
            for c in all() {
                assert_eq!(drawn(&c.to_string()), Some(c));
                let out = layout(&[&c.to_string()], &grid);
                let pixels = painted(&out, grid.stroke());
                assert!(!pixels.is_empty() || !out.slants.is_empty(), "{c}");
                for ((x, y), times) in pixels {
                    let is_inside =
                        (cell.x0..cell.x1).contains(&x) && (cell.y0..cell.y1).contains(&y);
                    assert!(is_inside && times == 1, "{c} at {x} {y}, {times} times");
                }
            }
        }
        assert_eq!(drawn("a"), None);
        assert_eq!(drawn("█\u{301}"), None);
    }

    #[test]
    fn full_blocks_and_grounds_are_one_area() {
        for grid in grids() {
            let blocks = layout(&["████████████"; 5], &grid);
            let mut fills = Fills::default();
            for row in 0..5 {
                (0..12).for_each(|col| {
                    fills.ground(row, col, 1, white().opacity(0.1 * (col % 3 + 1) as f32))
                });
            }
            let (from, to) = (grid.cell(0, 0), grid.cell(4, 11));
            for out in [blocks, fills.layout(&grid)] {
                let pixels = painted(&out, grid.stroke());
                assert!(pixels.values().all(|times| *times == 1));
                let area = (to.x1 - from.x0) * (to.y1 - from.y0);
                assert_eq!(pixels.len() as i32, area);
            }
            assert_eq!(layout(&["████████████"; 5], &grid).boxes.len(), 5);
        }
    }

    #[test]
    fn a_shape_lies_over_the_ground_of_its_cell() {
        let (done, left) = (white(), white().opacity(0.5));
        for grid in grids() {
            let mut fills = Fills::default();
            fills.ground(0, 0, 1, done);
            fills.ground(0, 1, 1, left);
            fills.shape(0, 1, '▌', done);
            let half = layout(&[" ▌"], &grid).boxes[0].0;
            assert_eq!(fills.layout(&grid).boxes, [(half, done)]);
        }
    }

    /// The pixels of `c` along the edge at which it meets the next cell: at the right, or below.
    fn edge(c: char, grid: &Grid, below: bool, far: bool) -> Vec<i32> {
        let cell = grid.cell(0, 0);
        let out = layout(&[&c.to_string()], grid);
        let at = match (below, far) {
            (true, true) => cell.y1 - 1,
            (true, false) => cell.y0,
            (false, true) => cell.x1 - 1,
            (false, false) => cell.x0,
        };
        let pixels = painted(&out, grid.stroke()).into_keys();
        let turned = pixels.map(|(x, y)| if below { (y, x) } else { (x, y) });
        let mut found: Vec<i32> = turned.filter(|p| p.0 == at).map(|p| p.1).collect();
        found.sort_unstable();
        found
    }

    #[test]
    fn lines_of_a_kind_meet_at_every_edge() {
        let bends = [0x0110, 0x0011, 0x1001, 0x1100];
        for grid in grids() {
            for (n, mut arms) in (0x2500u32..).zip(LINES) {
                let c = char::from_u32(n).unwrap();
                match n {
                    0x256d..=0x2570 => arms = bends[(n - 0x256d) as usize],
                    _ if arms == 0 => continue,
                    _ => {}
                }
                for (digit, plain, below, far) in [
                    (12, " │┃║", true, false),
                    (8, " ─━═", false, true),
                    (4, " │┃║", true, true),
                    (0, " ─━═", false, false),
                ] {
                    let wanted = match (arms >> digit & 0xf) as usize {
                        0 => vec![],
                        kind => edge(plain.chars().nth(kind).unwrap(), &grid, below, !far),
                    };
                    assert_eq!(edge(c, &grid, below, far), wanted, "{c} {digit}");
                }
            }
        }
    }

    #[test]
    fn a_line_across_the_screen_is_one_box() {
        for grid in grids() {
            for (text, boxes) in [("────────", 1), ("══════", 2), ("──┼──┬──", 4)]
            {
                assert_eq!(layout(&[text], &grid).boxes.len(), boxes, "{text}");
            }
        }
    }
}
