//! 16×16 vector icons drawn with egui primitives, and flat toolbar buttons.

use super::theme::{Palette, pal};
use egui::{Color32, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Icon {
    Run,
    RunScript,
    Stop,
    Refresh,
    Plus,
    Gear,
    Close,
    ChevronRight,
    ChevronDown,
    /// Chevron up — the numeric field's top arrow (`widgets::spin`)
    ChevronUp,
    Database,
    Schema,
    Table,
    View,
    Column,
    Key,
    Console,
    Sort,
    SortAsc,
    SortDesc,
    Copy,
    /// Arrow down into a tray — export data to a file
    Export,
    /// Arrow up out of a tray — import data from a file into the table (like `Submit` — "into the DB")
    Import,
    Open,
    Menu,
    Search,
    Sun,
    Moon,
    Power,
    Check,
    Cross,
    Edit,
    Collapse,
    Prev,
    Next,
    Pin,
    PinFilled,
    First,
    Last,
    /// Funnel — local filter
    Filter,
    /// Eye — preview of changes
    Eye,
    /// Arrow up — send changes to the DB
    Submit,
    /// Arrow back — revert changes
    Revert,
    /// Thin arrow up — previous search match
    ArrowUp,
    /// Thin arrow down — next search match
    ArrowDown,
    /// "i" in a circle — information notification
    Info,
    /// "!" in a triangle — warning
    Warning,
    /// Table with a highlighted column — jump to a column by name; toolbar icon size
    /// (`Column` is smaller, for the tree and tooltips)
    GotoColumn,
    /// Table with a filled name column on the left — record view (rows and columns swapped)
    Transpose,
    /// Dash — hide the panel (results stay)
    Minimize,
    /// Check mark — commit the transaction (COMMIT); drawn like `Check`, but it is an action, not a status
    Commit,
    /// Red counterclockwise arrow in a circle (mirror of `Refresh`) — roll back the transaction (ROLLBACK).
    /// Not `Revert`: that one reverts unsaved grid edits, and both buttons sit on the same panel
    Rollback,
    /// A table row and "+" below it — add a row. Not `Plus` (new console) and not a dash:
    /// a single dash already means `Minimize`
    RowAdd,
    /// A row and its filled copy below it — clone the row. Not `Copy`: that one copies to the clipboard
    RowClone,
    /// A row and "−" below it, red — mark the row for deletion
    RowDelete,
    /// Closed folder: the connections folder, an object group in the tree
    Folder,
    /// "ƒ" — function or procedure
    Function,
    /// "1 2 3" — sequence
    Sequence,
    /// Lightning bolt — trigger
    Trigger,
    /// List with marks — index
    Index,
    /// Key with an arrow — foreign key
    ForeignKey,
    /// Tree of bars of different lengths — query plan (EXPLAIN)
    Plan,
    /// The same tree, last node a play triangle: plan with execution (EXPLAIN ANALYZE)
    PlanAnalyze,
}

impl Icon {
    /// Default color: for some icons it is "semantic".
    pub fn color(self, p: &Palette) -> Color32 {
        match self {
            // green ones run a query (plan analysis too)
            Icon::Run | Icon::RunScript | Icon::PlanAnalyze | Icon::Check | Icon::Submit | Icon::Commit => p.green,
            Icon::Stop | Icon::Cross | Icon::Power | Icon::Rollback | Icon::RowDelete => p.red,
            Icon::Key | Icon::Warning | Icon::Trigger => p.orange,
            Icon::Function => p.func,
            Icon::ForeignKey => p.blue,
            Icon::Folder | Icon::Index | Icon::Sequence => p.weak,
            Icon::Table => p.blue,
            Icon::View => p.violet,
            Icon::Database | Icon::Schema => p.blue,
            _ => p.icon,
        }
    }
}

fn st(c: Color32) -> Stroke {
    Stroke::new(1.3, c)
}

/// Draws an icon in the square `r` (usually 16×16).
pub fn paint(p: &Painter, r: Rect, icon: Icon, c: Color32) {
    let s = r.width() / 16.0;
    let at = |x: f32, y: f32| pos2(r.left() + x * s, r.top() + y * s);
    let line = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment([at(a.0, a.1), at(b.0, b.1)], st(c));
    };
    let poly = |pts: &[(f32, f32)], fill: bool| {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| at(x, y)).collect();
        if fill {
            p.add(Shape::convex_polygon(v, c, Stroke::NONE));
        } else {
            p.add(Shape::closed_line(v, st(c)));
        }
    };
    // Open polyline: the last segment does not return to the first point
    let path = |pts: &[(f32, f32)]| {
        p.add(Shape::line(pts.iter().map(|&(x, y)| at(x, y)).collect(), st(c)));
    };
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(at(x0, y0), at(x1, y1));
    match icon {
        Icon::Run => poly(&[(4.0, 2.5), (13.0, 8.0), (4.0, 13.5)], true),
        Icon::RunScript => {
            poly(&[(2.0, 3.0), (9.0, 8.0), (2.0, 13.0)], true);
            poly(&[(8.0, 3.0), (15.0, 8.0), (8.0, 13.0)], true);
        }
        Icon::Stop => {
            p.rect_filled(rect(3.5, 3.5, 12.5, 12.5), 1.5, c);
        }
        Icon::Refresh => {
            let ctr = at(8.0, 8.0);
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = -0.6 + i as f32 * (4.6 / 20.0);
                    ctr + vec2(a.cos(), a.sin()) * 5.2 * s
                })
                .collect();
            p.add(Shape::line(pts, st(c)));
            poly(&[(12.6, 2.6), (13.6, 7.0), (9.4, 5.6)], true);
        }
        Icon::Plus => {
            line((8.0, 3.0), (8.0, 13.0));
            line((3.0, 8.0), (13.0, 8.0));
        }
        Icon::Gear => {
            let ctr = at(8.0, 8.0);
            p.circle_stroke(ctr, 2.2 * s, st(c));
            p.circle_stroke(ctr, 4.6 * s, st(c));
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let d = vec2(a.cos(), a.sin());
                p.line_segment([ctr + d * 4.6 * s, ctr + d * 6.6 * s], Stroke::new(2.0, c));
            }
        }
        Icon::Close | Icon::Cross => {
            line((4.0, 4.0), (12.0, 12.0));
            line((12.0, 4.0), (4.0, 12.0));
        }
        Icon::Minimize => line((4.0, 8.0), (12.0, 8.0)),
        Icon::RowAdd | Icon::RowClone | Icon::RowDelete => {
            // table row on top: frame and the border of two cells
            let row = |y0: f32, y1: f32| {
                p.rect_stroke(rect(1.5, y0, 14.5, y1), 1.0, st(c), StrokeKind::Inside);
                line((6.0, y0 + 0.5), (6.0, y1 - 0.5));
            };
            row(1.5, 6.5);
            let bold = |a: (f32, f32), b: (f32, f32)| p.line_segment([at(a.0, a.1), at(b.0, b.1)], Stroke::new(1.6, c));
            match icon {
                Icon::RowAdd => {
                    bold((8.0, 8.5), (8.0, 15.0));
                    bold((4.75, 11.75), (11.25, 11.75));
                }
                Icon::RowDelete => {
                    bold((4.5, 11.75), (11.5, 11.75));
                }
                _ => {
                    p.rect_filled(rect(1.5, 9.0, 14.5, 14.0), 1.0, c.gamma_multiply(0.45));
                    row(9.0, 14.0);
                }
            }
        }
        Icon::ChevronRight => {
            line((6.0, 4.0), (10.0, 8.0));
            line((10.0, 8.0), (6.0, 12.0));
        }
        Icon::ChevronDown => {
            line((4.0, 6.0), (8.0, 10.0));
            line((8.0, 10.0), (12.0, 6.0));
        }
        Icon::ChevronUp => {
            line((4.0, 10.0), (8.0, 6.0));
            line((8.0, 6.0), (12.0, 10.0));
        }
        Icon::Prev => {
            line((10.0, 3.5), (5.5, 8.0));
            line((5.5, 8.0), (10.0, 12.5));
        }
        Icon::Next => {
            line((6.0, 3.5), (10.5, 8.0));
            line((10.5, 8.0), (6.0, 12.5));
        }
        Icon::Database | Icon::Schema => {
            let (x0, x1) = if icon == Icon::Schema { (3.5, 12.5) } else { (2.5, 13.5) };
            let top = Rect::from_min_max(at(x0, 2.0), at(x1, 5.5));
            p.add(Shape::ellipse_stroke(top.center(), top.size() / 2.0, st(c)));
            line((x0, 3.75), (x0, 12.25));
            line((x1, 3.75), (x1, 12.25));
            let bottom: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let a = i as f32 * std::f32::consts::PI / 12.0;
                    let rx = (x1 - x0) / 2.0;
                    at((x0 + x1) / 2.0 + rx * a.cos(), 12.25 + 1.75 * a.sin())
                })
                .collect();
            p.add(Shape::line(bottom, st(c)));
            if icon == Icon::Database {
                let mid: Vec<Pos2> = (0..=12)
                    .map(|i| {
                        let a = i as f32 * std::f32::consts::PI / 12.0;
                        at(8.0 + 5.5 * a.cos(), 8.0 + 1.75 * a.sin())
                    })
                    .collect();
                p.add(Shape::line(mid, st(c)));
            }
        }
        Icon::Table | Icon::View => {
            let r0 = rect(2.0, 3.0, 14.0, 13.0);
            p.rect_filled(rect(2.0, 3.0, 14.0, 6.0), 1.0, c);
            p.rect_stroke(r0, 1.0, st(c), StrokeKind::Inside);
            line((2.5, 9.5), (13.5, 9.5));
            line((8.0, 6.0), (8.0, 12.5));
        }
        Icon::Column => {
            p.rect_stroke(rect(3.0, 3.0, 13.0, 13.0), 1.0, st(c), StrokeKind::Inside);
            p.rect_filled(rect(6.5, 3.0, 9.5, 13.0), 0.0, c);
        }
        Icon::Transpose => {
            // field names are the filled column on the left, record values are rows on the right
            p.rect_filled(rect(2.0, 2.5, 6.5, 13.5), 0.0, c.gamma_multiply(0.45));
            p.rect_stroke(rect(2.0, 2.5, 14.0, 13.5), 1.5, st(c), StrokeKind::Inside);
            line((6.5, 3.0), (6.5, 13.0));
            line((2.5, 6.2), (13.5, 6.2));
            line((2.5, 9.8), (13.5, 9.8));
        }
        Icon::GotoColumn => {
            p.rect_filled(rect(6.0, 2.5, 10.0, 13.5), 0.0, c.gamma_multiply(0.45));
            p.rect_stroke(rect(2.0, 2.5, 14.0, 13.5), 1.5, st(c), StrokeKind::Inside);
            line((6.0, 3.0), (6.0, 13.0));
            line((10.0, 3.0), (10.0, 13.0));
        }
        Icon::Key => {
            p.circle_stroke(at(5.0, 8.0), 3.0 * s, Stroke::new(1.6, c));
            line((8.0, 8.0), (14.5, 8.0));
            line((12.0, 8.0), (12.0, 11.0));
            line((14.0, 8.0), (14.0, 10.5));
        }
        Icon::Console => {
            p.rect_stroke(rect(1.5, 2.5, 14.5, 13.5), 2.0, st(c), StrokeKind::Inside);
            line((4.0, 6.0), (6.5, 8.0));
            line((6.5, 8.0), (4.0, 10.0));
            line((8.0, 10.5), (12.0, 10.5));
        }
        Icon::Sort => {
            poly(&[(5.0, 2.5), (8.0, 6.5), (2.0, 6.5)], true);
            poly(&[(11.0, 13.5), (14.0, 9.5), (8.0, 9.5)], true);
        }
        Icon::SortAsc => poly(&[(8.0, 4.0), (13.0, 11.0), (3.0, 11.0)], true),
        Icon::SortDesc => poly(&[(8.0, 12.0), (13.0, 5.0), (3.0, 5.0)], true),
        Icon::Copy => {
            p.rect_stroke(rect(5.0, 5.0, 14.0, 14.0), 1.5, st(c), StrokeKind::Inside);
            // The back sheet is visible only above and to the left of the front one
            path(&[(5.0, 11.0), (2.0, 11.0), (2.0, 2.0), (11.0, 2.0), (11.0, 5.0)]);
        }
        Icon::Export => {
            line((8.0, 2.0), (8.0, 10.0));
            line((4.5, 6.5), (8.0, 10.0));
            line((11.5, 6.5), (8.0, 10.0));
            line((2.5, 10.5), (2.5, 13.5));
            line((2.5, 13.5), (13.5, 13.5));
            line((13.5, 13.5), (13.5, 10.5));
        }
        Icon::Import => {
            line((8.0, 10.0), (8.0, 2.0));
            line((4.5, 5.5), (8.0, 2.0));
            line((11.5, 5.5), (8.0, 2.0));
            line((2.5, 10.5), (2.5, 13.5));
            line((2.5, 13.5), (13.5, 13.5));
            line((13.5, 13.5), (13.5, 10.5));
        }
        Icon::Open => {
            // Back wall with a tab; on the right it goes under the folded-down front
            path(&[(12.5, 7.0), (12.5, 5.0), (7.0, 5.0), (5.5, 3.5), (1.5, 3.5), (1.5, 12.5)]);
            // Front wall — a parallelogram slanting to the right
            poly(&[(1.5, 12.5), (4.0, 7.0), (14.5, 7.0), (12.0, 12.5)], false);
        }
        Icon::Menu => {
            line((2.5, 4.0), (13.5, 4.0));
            line((2.5, 8.0), (13.5, 8.0));
            line((2.5, 12.0), (13.5, 12.0));
        }
        Icon::Search => {
            p.circle_stroke(at(7.0, 7.0), 4.3 * s, st(c));
            p.line_segment([at(10.2, 10.2), at(14.0, 14.0)], Stroke::new(1.8, c));
        }
        Icon::Sun => {
            let ctr = at(8.0, 8.0);
            p.circle_stroke(ctr, 3.0 * s, st(c));
            for i in 0..8 {
                let a = i as f32 * std::f32::consts::TAU / 8.0;
                let d = vec2(a.cos(), a.sin());
                p.line_segment([ctr + d * 4.8 * s, ctr + d * 6.6 * s], st(c));
            }
        }
        Icon::Moon => {
            // Crescent: an outer circle arc and an inner "biting" circle arc. Both arcs end
            // exactly at the circle intersection points — otherwise closing the shape would add extra segments.
            let pts = crescent((8.0, 8.0), 6.0, (11.2, 4.8), 4.7);
            p.add(Shape::closed_line(pts.into_iter().map(|(x, y)| at(x, y)).collect(), st(c)));
        }
        Icon::Power => {
            let ctr = at(8.0, 8.5);
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = -std::f32::consts::FRAC_PI_2 + 0.75 + i as f32 * ((std::f32::consts::TAU - 1.5) / 20.0);
                    ctr + vec2(a.cos(), a.sin()) * 5.0 * s
                })
                .collect();
            p.add(Shape::line(pts, st(c)));
            line((8.0, 2.0), (8.0, 8.0));
        }
        Icon::Check | Icon::Commit => {
            p.add(Shape::line(vec![at(3.0, 8.5), at(6.5, 12.0), at(13.0, 4.5)], Stroke::new(1.8, c)));
        }
        Icon::Rollback => {
            // mirror of `Refresh`: the same counterclockwise arc, arrowhead top left (and the color is red — see `color`)
            let ctr = at(8.0, 8.0);
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = -0.6 + i as f32 * (4.6 / 20.0);
                    ctr + vec2(-a.cos(), a.sin()) * 5.2 * s
                })
                .collect();
            p.add(Shape::line(pts, st(c)));
            poly(&[(3.4, 2.6), (2.4, 7.0), (6.6, 5.6)], true);
        }
        Icon::Edit => {
            poly(&[(10.5, 2.5), (13.5, 5.5), (5.5, 13.5), (2.5, 13.5), (2.5, 10.5)], false);
            line((9.0, 4.0), (12.0, 7.0));
        }
        Icon::Collapse => {
            line((4.0, 8.0), (8.0, 4.0));
            line((8.0, 4.0), (12.0, 8.0));
            line((4.0, 12.5), (8.0, 8.5));
            line((8.0, 8.5), (12.0, 12.5));
        }
        Icon::Pin | Icon::PinFilled => {
            poly(&[(9.5, 1.5), (14.5, 6.5), (11.5, 9.5), (6.5, 4.5)], icon == Icon::PinFilled);
            line((4.5, 6.5), (9.5, 11.5));
            line((7.0, 9.0), (2.0, 14.0));
        }
        Icon::First => {
            line((4.0, 3.5), (4.0, 12.5));
            line((11.5, 3.5), (7.0, 8.0));
            line((7.0, 8.0), (11.5, 12.5));
        }
        Icon::Last => {
            line((12.0, 3.5), (12.0, 12.5));
            line((4.5, 3.5), (9.0, 8.0));
            line((9.0, 8.0), (4.5, 12.5));
        }
        Icon::Filter => {
            poly(&[(2.0, 3.0), (14.0, 3.0), (9.5, 8.5), (9.5, 13.5), (6.5, 12.0), (6.5, 8.5)], false);
        }
        Icon::Eye => {
            let top: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let t = i as f32 / 12.0;
                    at(1.5 + 13.0 * t, 8.0 - 4.6 * (t * std::f32::consts::PI).sin())
                })
                .collect();
            let bottom: Vec<Pos2> = top.iter().map(|q| pos2(q.x, 2.0 * at(0.0, 8.0).y - q.y)).collect();
            p.add(Shape::line(top, st(c)));
            p.add(Shape::line(bottom, st(c)));
            p.circle_filled(at(8.0, 8.0), 2.2 * s, c);
        }
        Icon::Submit => {
            line((8.0, 13.0), (8.0, 3.5));
            line((3.5, 7.5), (8.0, 3.0));
            line((8.0, 3.0), (12.5, 7.5));
        }
        Icon::Revert => {
            let ctr = at(8.5, 9.0);
            let pts: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = std::f32::consts::PI * (1.0 + i as f32 / 16.0 * 1.25);
                    ctr + vec2(a.cos(), a.sin()) * 5.0 * s
                })
                .collect();
            p.add(Shape::line(pts, st(c)));
            poly(&[(0.8, 8.4), (6.2, 8.4), (3.5, 12.2)], true);
        }
        Icon::ArrowUp => {
            line((8.0, 12.5), (8.0, 4.0));
            path(&[(4.5, 7.5), (8.0, 4.0), (11.5, 7.5)]);
        }
        Icon::ArrowDown => {
            line((8.0, 3.5), (8.0, 12.0));
            path(&[(4.5, 8.5), (8.0, 12.0), (11.5, 8.5)]);
        }
        Icon::Info => {
            p.circle_stroke(at(8.0, 8.0), 6.0 * s, st(c));
            p.circle_filled(at(8.0, 5.0), 0.9 * s, c);
            line((8.0, 7.2), (8.0, 11.5));
        }
        Icon::Warning => {
            poly(&[(8.0, 2.0), (14.5, 13.5), (1.5, 13.5)], false);
            line((8.0, 6.3), (8.0, 9.8));
            p.circle_filled(at(8.0, 11.7), 0.9 * s, c);
        }
        Icon::Folder => {
            // tab top left and body
            path(&[(1.5, 12.5), (1.5, 3.5), (5.5, 3.5), (7.0, 5.0), (14.5, 5.0), (14.5, 12.5), (1.5, 12.5)]);
            line((1.5, 7.0), (14.5, 7.0));
        }
        Icon::Function => {
            // "ƒ": hook on top, slanted stem and crossbar
            p.add(Shape::line(
                vec![at(12.0, 3.0), at(10.5, 2.0), at(9.0, 2.6), at(8.2, 5.0), at(6.8, 12.0), at(6.0, 13.8), at(4.2, 14.0)],
                Stroke::new(1.5, c),
            ));
            line((5.0, 6.5), (11.0, 6.5));
        }
        Icon::Sequence => {
            // three steps of increasing height
            p.rect_filled(rect(2.0, 10.0, 5.0, 14.0), 0.5, c);
            p.rect_filled(rect(6.5, 6.5, 9.5, 14.0), 0.5, c);
            p.rect_filled(rect(11.0, 2.5, 14.0, 14.0), 0.5, c);
        }
        Icon::Plan => {
            // root and two nested nodes; bar length is like the time bar in the plan tree
            p.rect_filled(rect(2.5, 2.5, 13.5, 4.5), 0.5, c);
            path(&[(4.5, 4.5), (4.5, 12.5), (6.5, 12.5)]);
            line((4.5, 8.0), (6.5, 8.0));
            p.rect_filled(rect(7.5, 7.0, 13.5, 9.0), 0.5, c);
            p.rect_filled(rect(7.5, 11.5, 11.0, 13.5), 0.5, c);
        }
        Icon::PlanAnalyze => {
            p.rect_filled(rect(2.5, 2.5, 13.5, 4.5), 0.5, c);
            path(&[(4.5, 4.5), (4.5, 12.5), (6.5, 12.5)]);
            line((4.5, 8.0), (6.5, 8.0));
            p.rect_filled(rect(7.5, 7.0, 13.5, 9.0), 0.5, c);
            poly(&[(7.0, 9.8), (13.5, 12.6), (7.0, 15.4)], true);
        }
        Icon::Trigger => poly(&[(9.5, 1.5), (3.5, 9.0), (7.5, 9.0), (6.0, 14.5), (12.5, 6.5), (8.5, 6.5)], false),
        Icon::Index => {
            for y in [4.0, 8.0, 12.0] {
                p.circle_filled(at(3.0, y), 1.1 * s, c);
                line((6.0, y), (14.0, y));
            }
        }
        Icon::ForeignKey => {
            // smaller key and an arrow to the upper right
            p.circle_stroke(at(4.5, 10.5), 2.5 * s, Stroke::new(1.5, c));
            line((7.0, 10.5), (12.0, 10.5));
            line((10.5, 10.5), (10.5, 13.0));
            line((9.0, 2.5), (14.0, 2.5));
            line((14.0, 2.5), (14.0, 7.5));
            line((14.0, 2.5), (9.5, 7.0));
        }
    }
}

/// Crescent outline in 16×16 grid coordinates: outside is the arc of circle (c1, r1), inside is the arc of circle
/// (c2, r2) that "bites" it. The arcs meet exactly at the circle intersection points.
fn crescent(c1: (f32, f32), r1: f32, c2: (f32, f32), r2: f32) -> Vec<(f32, f32)> {
    use std::f32::consts::{PI, TAU};
    const N: usize = 32;
    let (dx, dy) = (c2.0 - c1.0, c2.1 - c1.1);
    let d = dx.hypot(dy);
    let base = dy.atan2(dx);
    // distance from c1 to the common chord and the half-angles of the arcs resting on it
    let a = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let (h1, h2) = ((a / r1).acos(), ((d - a) / r2).acos());
    let arc = |(cx, cy): (f32, f32), r: f32, from: f32, to: f32| {
        (0..=N).map(move |i| {
            let t = from + (to - from) * i as f32 / N as f32;
            (cx + r * t.cos(), cy + r * t.sin())
        })
    };
    let mut pts: Vec<(f32, f32)> = arc(c1, r1, base + h1, base + TAU - h1).collect();
    // the inner arc starts where the outer one ended and arrives at its first point
    pts.extend(arc(c2, r2, base + PI + h2, base + PI - h2).skip(1));
    pts.pop();
    pts
}

/// Icon button width (guideline section 4: 26 × 24).
pub const BUTTON_WIDTH: f32 = 26.0;

/// Flat icon button, like in IDE toolbars.
pub fn button(ui: &mut Ui, icon: Icon, tip: &str) -> Response {
    button_ex(ui, icon, true, None, tip)
}

pub fn button_ex(ui: &mut Ui, icon: Icon, enabled: bool, color: Option<Color32>, tip: &str) -> Response {
    let p = pal(ui.ctx());
    let size = vec2(BUTTON_WIDTH, super::theme::us(24.0).max(24.0));
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
        ui.painter().rect_filled(rect, 4.0, p.hover);
    }
    let c = if enabled { color.unwrap_or(icon.color(&p)) } else { p.disabled };
    paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(16.0)), icon, c);
    if tip.is_empty() { resp } else { resp.on_hover_text(tip) }
}

/// Flat text button (with an optional dropdown chevron).
pub fn text_button(ui: &mut Ui, text: &str, dropdown: bool, enabled: bool) -> Response {
    let p = pal(ui.ctx());
    let font = super::theme::ui_font(super::theme::text_size::COMPACT);
    let color = if enabled { p.text } else { p.disabled };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font, color);
    let w = galley.size().x + 14.0 + if dropdown { 14.0 } else { 0.0 };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, super::theme::us(24.0).max(24.0)), if enabled { Sense::click() } else { Sense::hover() });
    if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
        ui.painter().rect_filled(rect, 4.0, p.hover);
    }
    let text_pos = pos2(rect.left() + 7.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(text_pos, galley, color);
    if dropdown {
        let r = Rect::from_center_size(pos2(rect.right() - 11.0, rect.center().y), Vec2::splat(12.0));
        paint(ui.painter(), r, Icon::ChevronDown, p.weak);
    }
    resp
}

/// Vertical separator in a toolbar.
pub fn separator(ui: &mut Ui) {
    let p = pal(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(9.0, 24.0), Sense::hover());
    ui.painter().vline(rect.center().x, (rect.top() + 4.0)..=(rect.bottom() - 4.0), Stroke::new(1.0, p.border));
}

#[cfg(test)]
mod tests {
    use super::crescent;

    #[test]
    fn moon_is_a_clean_crescent_without_stray_lines() {
        let (c1, r1, c2, r2) = ((8.0, 8.0), 6.0, (11.2, 4.8), 4.7);
        let pts = crescent(c1, r1, c2, r2);
        let dist = |p: (f32, f32), c: (f32, f32)| (p.0 - c.0).hypot(p.1 - c.1);
        for &p in &pts {
            assert!(p.0.is_finite() && p.1.is_finite());
            assert!(dist(p, c1) <= r1 + 1e-3, "{p:?} sticks out of the moon circle");
            assert!(dist(p, c2) >= r2 - 1e-3, "{p:?} goes into the cutout");
            assert!((0.0..=16.0).contains(&p.0) && (0.0..=16.0).contains(&p.1), "{p:?} is outside the icon");
        }
        // the outline is closed without long bridges between arc ends
        for i in 0..pts.len() {
            let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
            assert!(dist(a, b) < 1.0, "segment {a:?}–{b:?} is an extra line");
        }
    }
}
