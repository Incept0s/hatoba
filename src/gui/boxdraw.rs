//! Box drawing (U+2500..U+257F) and block elements (U+2580..U+259F) are
//! drawn as geometry rather than taken from the font, so lines join across
//! cells whatever font, size and line spacing is in use.  The Windows
//! version achieves this with its "Tera Special" font.

use eframe::egui::{pos2, Color32, Painter, Pos2, Rect, Stroke, Vec2};

/// Arms of each character as "URDL" weights: 0 none, 1 light, 2 heavy, 3 double.
const ARMS: [&str; 128] = [
    "0101", "0202", "1010", "2020", "0101", "0202", "1010", "2020", "0101", "0202", "1010", "2020", // 2500
    "0110", "0210", "0120", "0220", "0011", "0012", "0021", "0022", // 250C
    "1100", "1200", "2100", "2200", "1001", "1002", "2001", "2002", // 2514
    "1110", "1210", "2110", "1120", "2120", "2210", "1220", "2220", // 251C
    "1011", "1012", "2011", "1021", "2021", "2012", "1022", "2022", // 2524
    "0111", "0112", "0211", "0212", "0121", "0122", "0221", "0222", // 252C
    "1101", "1102", "1201", "1202", "2101", "2102", "2201", "2202", // 2534
    "1111", "1112", "1211", "1212", "2111", "1121", "2121", "2112", // 253C
    "2211", "1122", "1221", "2212", "1222", "2122", "2221", "2222", // 2544
    "0101", "0202", "1010", "2020", // 254C dashes
    "0303", "3030", "0310", "0130", "0330", "0013", "0031", "0033", // 2550
    "1300", "3100", "3300", "1003", "3001", "3003", // 2558
    "1310", "3130", "3330", "1013", "3031", "3033", // 255E
    "0313", "0131", "0333", "1303", "3101", "3303", // 2564
    "1313", "3131", "3333", // 256A
    "0110", "0011", "1001", "1100", // 256D arcs
    "", "", "", // 2571 diagonals
    "0001", "1000", "0100", "0010", "0002", "2000", "0200", "0020", // 2574
    "0201", "1020", "0102", "2010", // 257C
];

pub fn handles(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259F)
}

fn fill(p: &Painter, r: Rect, color: Color32) {
    p.rect_filled(r, 0.0, color);
}

/// Draw `c` into the cell `rect`.  Coordinates are snapped to pixels by the
/// caller's choice of `rect`; `ppp` is pixels per point.
pub fn draw(p: &Painter, rect: Rect, c: char, color: Color32, ppp: f32) {
    let cp = c as u32;
    if cp >= 0x2580 {
        blocks(p, rect, cp, color);
        return;
    }
    let idx = (cp - 0x2500) as usize;
    let px = 1.0 / ppp;
    // line widths in whole pixels
    let light = ((rect.height() * ppp / 14.0).round().max(1.0)) * px;
    let heavy = (light * 2.0).max(light + px);
    let cx = snap(rect.center().x - light / 2.0, ppp) + light / 2.0;
    let cy = snap(rect.center().y - light / 2.0, ppp) + light / 2.0;

    if (0x2571..=0x2573).contains(&cp) {
        let s = Stroke::new(light, color);
        if cp != 0x2572 {
            p.line_segment([rect.left_bottom(), rect.right_top()], s);
        }
        if cp != 0x2571 {
            p.line_segment([rect.left_top(), rect.right_bottom()], s);
        }
        return;
    }
    if (0x256D..=0x2570).contains(&cp) {
        arc(p, rect, cp, pos2(cx, cy), light, color);
        return;
    }
    // dashed lines: two, three or four dashes per cell
    let dashes = match cp {
        0x2504..=0x2507 => 3,
        0x2508..=0x250B => 4,
        0x254C..=0x254F => 2,
        _ => 0,
    };
    if dashes > 0 {
        let (horizontal, thick) = match cp {
            0x2504 | 0x2508 | 0x254C => (true, light),
            0x2505 | 0x2509 | 0x254D => (true, heavy),
            0x2506 | 0x250A | 0x254E => (false, light),
            _ => (false, heavy),
        };
        let n = dashes as f32;
        let len = if horizontal { rect.width() } else { rect.height() };
        // each dash takes 60 % of its slot, centred, so cells join evenly
        let (slot, dash) = (len / n, (len / n * 0.6).max(px));
        for i in 0..dashes {
            let a = i as f32 * slot + (slot - dash) / 2.0;
            let r = if horizontal {
                let x = snap(rect.left() + a, ppp);
                Rect::from_min_max(pos2(x, cy - thick / 2.0), pos2(snap(x + dash, ppp).max(x + px), cy + thick / 2.0))
            } else {
                let y = snap(rect.top() + a, ppp);
                Rect::from_min_max(pos2(cx - thick / 2.0, y), pos2(cx + thick / 2.0, snap(y + dash, ppp).max(y + px)))
            };
            fill(p, r, color);
        }
        return;
    }
    let arms = ARMS[idx].as_bytes();
    if arms.len() != 4 {
        return;
    }
    let w = |i: usize| (arms[i] - b'0') as u32;
    let (u, r, d, l) = (w(0), w(1), w(2), w(3));
    let width = |k: u32| match k {
        2 => heavy,
        _ => light,
    };
    // distance between the two strokes of a double line
    let off = (light + px).max(2.0 * px);
    // 0 = up, 1 = right, 2 = down, 3 = left
    let weights = [u, r, d, l];
    for dir in 0..4 {
        let k = weights[dir];
        if k == 0 {
            continue;
        }
        let opposite = weights[(dir + 2) % 4];
        let perp = [weights[(dir + 3) % 4], weights[(dir + 1) % 4]];
        let lw = width(k);
        if k == 3 {
            // perp[0] lies on the side of offset -1, perp[1] on +1
            for (side, sign) in [(0usize, -1.0f32), (1usize, 1.0f32)] {
                let near = perp[side];
                let far = perp[1 - side];
                let start = if near == 3 {
                    off
                } else if near != 0 {
                    0.0
                } else if far == 3 {
                    -off
                } else {
                    0.0
                };
                seg(p, rect, pos2(cx, cy), dir, sign * off, start - light / 2.0, light, color);
            }
        } else {
            let perp_double = perp[0] == 3 || perp[1] == 3;
            let start = if opposite != 0 || !perp_double {
                // reach half a line width past the centre so corners are square
                -perp.iter().map(|&x| width(x.max(1))).fold(0.0f32, f32::max) / 2.0
            } else {
                off - light / 2.0
            };
            seg(p, rect, pos2(cx, cy), dir, 0.0, start, lw, color);
        }
    }
}

fn snap(v: f32, ppp: f32) -> f32 {
    (v * ppp).round() / ppp
}

/// One arm: a rectangle from the centre towards the edge of the cell.
#[allow(clippy::too_many_arguments)]
fn seg(p: &Painter, cell: Rect, c: Pos2, dir: usize, side: f32, start: f32, w: f32, color: Color32) {
    let h = w / 2.0;
    let r = match dir {
        0 => Rect::from_min_max(pos2(c.x + side - h, cell.top()), pos2(c.x + side + h, c.y - start)),
        2 => Rect::from_min_max(pos2(c.x + side - h, c.y + start), pos2(c.x + side + h, cell.bottom())),
        1 => Rect::from_min_max(pos2(c.x + start, c.y + side - h), pos2(cell.right(), c.y + side + h)),
        _ => Rect::from_min_max(pos2(cell.left(), c.y + side - h), pos2(c.x - start, c.y + side + h)),
    };
    if r.width() > 0.0 && r.height() > 0.0 {
        fill(p, r, color);
    }
}

fn arc(p: &Painter, rect: Rect, cp: u32, c: Pos2, w: f32, color: Color32) {
    // quarter circle between the two arms, then straight to the edges
    let radius = (rect.width().min(rect.height()) / 2.0).max(1.0);
    let (sx, sy) = match cp {
        0x256D => (1.0, 1.0),   // down and right
        0x256E => (-1.0, 1.0),  // down and left
        0x256F => (-1.0, -1.0), // up and left
        _ => (1.0, -1.0),       // up and right
    };
    let centre = pos2(c.x + sx * radius, c.y + sy * radius);
    let mut pts: Vec<Pos2> = Vec::with_capacity(12);
    pts.push(pos2(c.x, if sy > 0.0 { rect.bottom() } else { rect.top() }));
    for i in 0..=8 {
        let a = std::f32::consts::FRAC_PI_2 * i as f32 / 8.0;
        pts.push(pos2(
            centre.x - sx * radius * a.cos(),
            centre.y - sy * radius * a.sin(),
        ));
    }
    pts.push(pos2(if sx > 0.0 { rect.right() } else { rect.left() }, c.y));
    p.add(eframe::egui::Shape::line(pts, Stroke::new(w, color)));
}

fn blocks(p: &Painter, r: Rect, cp: u32, color: Color32) {
    let (w, h) = (r.width(), r.height());
    let part = |x0: f32, y0: f32, x1: f32, y1: f32| {
        Rect::from_min_max(
            pos2(r.left() + w * x0, r.top() + h * y0),
            pos2(r.left() + w * x1, r.top() + h * y1),
        )
    };
    match cp {
        0x2580 => fill(p, part(0.0, 0.0, 1.0, 0.5), color),
        0x2581..=0x2588 => {
            let n = (cp - 0x2580) as f32 / 8.0;
            fill(p, part(0.0, 1.0 - n, 1.0, 1.0), color);
        }
        0x2589..=0x258F => {
            let n = (0x2590 - cp) as f32 / 8.0;
            fill(p, part(0.0, 0.0, n, 1.0), color);
        }
        0x2590 => fill(p, part(0.5, 0.0, 1.0, 1.0), color),
        0x2591..=0x2593 => {
            let a = match cp {
                0x2591 => 0.25,
                0x2592 => 0.5,
                _ => 0.75,
            };
            fill(p, r, color.gamma_multiply(a));
        }
        0x2594 => fill(p, part(0.0, 0.0, 1.0, 0.125), color),
        0x2595 => fill(p, part(0.875, 0.0, 1.0, 1.0), color),
        0x2596..=0x259F => {
            // quadrants: bit 0 upper left, 1 upper right, 2 lower left, 3 lower right
            let bits: u8 = match cp {
                0x2596 => 0b0100,
                0x2597 => 0b1000,
                0x2598 => 0b0001,
                0x2599 => 0b1101,
                0x259A => 0b1001,
                0x259B => 0b0111,
                0x259C => 0b1011,
                0x259D => 0b0010,
                0x259E => 0b0110,
                _ => 0b1110,
            };
            let q = [
                part(0.0, 0.0, 0.5, 0.5),
                part(0.5, 0.0, 1.0, 0.5),
                part(0.0, 0.5, 0.5, 1.0),
                part(0.5, 0.5, 1.0, 1.0),
            ];
            for (i, rect) in q.iter().enumerate() {
                if bits & (1 << i) != 0 {
                    fill(p, *rect, color);
                }
            }
        }
        _ => {}
    }
    let _ = Vec2::ZERO;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_complete() {
        assert_eq!(ARMS.len(), 128);
        for (i, a) in ARMS.iter().enumerate() {
            let cp = 0x2500 + i as u32;
            if (0x2571..=0x2573).contains(&cp) {
                assert!(a.is_empty());
            } else {
                assert_eq!(a.len(), 4, "U+{cp:04X}");
                assert!(a.bytes().all(|b| (b'0'..=b'3').contains(&b)));
            }
        }
        // spot checks against the Unicode chart
        assert_eq!(ARMS[0x0C], "0110"); // ┌
        assert_eq!(ARMS[0x3C], "1111"); // ┼
        assert_eq!(ARMS[0x54], "0330"); // ╔
        assert_eq!(ARMS[0x6C], "3333"); // ╬
        assert_eq!(ARMS[0x74], "0001"); // ╴
        assert_eq!(ARMS[0x7F], "2010"); // ╿
    }
}
