//! DBMS type badge: a small colored chip with letters (PG, MY, MA, SQ).

use crate::config::{ConnectionConfig, DriverKind};
use egui::{Align2, Color32, Painter, Rect};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DbBadge {
    Postgres,
    MySql,
    MariaDb,
    Sqlite,
}

impl DbBadge {
    pub const ALL: [DbBadge; 4] = [DbBadge::Postgres, DbBadge::MySql, DbBadge::MariaDb, DbBadge::Sqlite];

    /// Badge for a connection. MariaDB runs through the MySQL driver: that it is MariaDB is learned from the
    /// server version on first connect and remembered in settings (`ConnectionConfig::mariadb`).
    pub fn of(c: &ConnectionConfig) -> DbBadge {
        match c.driver {
            DriverKind::Postgres => DbBadge::Postgres,
            DriverKind::MySql if c.mariadb => DbBadge::MariaDb,
            DriverKind::MySql => DbBadge::MySql,
            DriverKind::Sqlite => DbBadge::Sqlite,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            DbBadge::Postgres => "PG",
            DbBadge::MySql => "MY",
            DbBadge::MariaDb => "MA",
            DbBadge::Sqlite => "SQ",
        }
    }

    /// The DBMS's brand color (not from the theme palette: white text on it is readable in any theme).
    pub fn color(self) -> Color32 {
        match self {
            DbBadge::Postgres => Color32::from_rgb(0x33, 0x67, 0x91),
            DbBadge::MySql => Color32::from_rgb(0xd9, 0x7a, 0x00),
            DbBadge::MariaDb => Color32::from_rgb(0xa8, 0x5a, 0x3c),
            DbBadge::Sqlite => Color32::from_rgb(0x0f, 0x80, 0xcc),
        }
    }
}

/// Draws the chip in the square `r` (usually 16×16).
pub fn paint(p: &Painter, r: Rect, badge: DbBadge) {
    p.rect_filled(r.shrink(1.0), 4.0, badge.color());
    p.text(r.center(), Align2::CENTER_CENTER, badge.label(), super::theme::ui_font(r.height() * 0.5), Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_follows_the_driver_and_the_remembered_mariadb_flag() {
        let mut my = ConnectionConfig::new(1, DriverKind::MySql);
        assert_eq!(DbBadge::of(&my), DbBadge::MySql);
        my.mariadb = true;
        assert_eq!(DbBadge::of(&my), DbBadge::MariaDb);
        assert_eq!(DbBadge::of(&ConnectionConfig::new(2, DriverKind::Postgres)), DbBadge::Postgres);
        assert_eq!(DbBadge::of(&ConnectionConfig::sqlite(3, "demo.db")), DbBadge::Sqlite);
        let labels: Vec<_> = DbBadge::ALL.iter().map(|b| b.label()).collect();
        assert_eq!(labels, ["PG", "MY", "MA", "SQ"]);
    }
}
