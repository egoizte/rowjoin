//! Creates a demo SQLite database: `cargo run --example demo_db -- demo.db`

use rusqlite::{Connection, params};

fn main() -> rusqlite::Result<()> {
    let path = std::env::args().nth(1).unwrap_or_else(|| "demo.db".into());
    let _ = std::fs::remove_file(&path);
    let mut db = Connection::open(&path)?;
    db.execute_batch(
        "CREATE TABLE customers (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            email TEXT UNIQUE,
            city TEXT,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
        CREATE TABLE products (
            id INTEGER PRIMARY KEY,
            title TEXT NOT NULL,
            category TEXT NOT NULL,
            price REAL NOT NULL CHECK (price >= 0),
            in_stock INTEGER NOT NULL DEFAULT 1
        );
        CREATE TABLE orders (
            id INTEGER PRIMARY KEY,
            customer_id INTEGER NOT NULL REFERENCES customers(id),
            ordered_at TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'new',
            comment TEXT
        );
        CREATE TABLE order_items (
            order_id INTEGER NOT NULL REFERENCES orders(id),
            product_id INTEGER NOT NULL REFERENCES products(id),
            qty INTEGER NOT NULL,
            PRIMARY KEY (order_id, product_id)
        );
        CREATE INDEX idx_orders_customer ON orders(customer_id);
        CREATE VIEW order_totals AS
            SELECT o.id AS order_id, c.name AS customer, o.status,
                   ROUND(SUM(oi.qty * p.price), 2) AS total
            FROM orders o
            JOIN customers c ON c.id = o.customer_id
            JOIN order_items oi ON oi.order_id = o.id
            JOIN products p ON p.id = oi.product_id
            GROUP BY o.id;",
    )?;

    let cities = ["Almaty", "Astana", "Moscow", "Kazan", "Novosibirsk", "Shymkent", "Minsk"];
    let first = ["Anna", "Boris", "Victor", "Galina", "Dmitry", "Elena", "Zhanna", "Igor", "Ksenia", "Oleg"];
    let last = ["Kim", "Garcia", "Novak", "Smith", "Tanaka", "Silva", "Chen", "Weber"];
    let products = [
        ("Laptop 14\"", "Electronics", 899.0),
        ("Wireless mouse", "Electronics", 24.5),
        ("Mechanical keyboard", "Electronics", 119.0),
        ("Monitor 27\"", "Electronics", 329.99),
        ("Coffee beans 1 kg", "Groceries", 18.4),
        ("Green tea", "Groceries", 6.75),
        ("City backpack", "Accessories", 59.0),
        ("Thermos mug", "Accessories", 21.0),
        ("Book “Rust for Beginners”", "Books", 35.0),
        ("Desk lamp", "Home", 42.9),
    ];

    let tx = db.transaction()?;
    let mut seed: u64 = 42;
    let mut rnd = |n: u64| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    for i in 0..500u64 {
        let f = first[rnd(first.len() as u64) as usize];
        let l = last[rnd(last.len() as u64) as usize];
        let city: Option<&str> = if rnd(10) == 0 { None } else { Some(cities[rnd(cities.len() as u64) as usize]) };
        tx.execute(
            "INSERT INTO customers(name, email, city, created_at) VALUES (?1, ?2, ?3, date('2025-01-01', ?4))",
            params![format!("{f} {l}"), format!("user{i}@example.com"), city, format!("+{} days", rnd(600))],
        )?;
    }
    for (t, c, p) in products {
        tx.execute("INSERT INTO products(title, category, price) VALUES (?1, ?2, ?3)", params![t, c, p])?;
    }
    let statuses = ["new", "paid", "shipped", "delivered", "cancelled"];
    for o in 1..=3000u64 {
        let comment: Option<String> = match rnd(8) {
            0 => Some("Call before delivery".into()),
            1 => Some("Leave at the door.\nThe intercom is broken".into()),
            _ => None,
        };
        tx.execute(
            "INSERT INTO orders(id, customer_id, ordered_at, status, comment) VALUES (?1, ?2, datetime('2025-03-01', ?3), ?4, ?5)",
            params![o as i64, (1 + rnd(500)) as i64, format!("+{} minutes", rnd(600 * 24 * 60)), statuses[rnd(5) as usize], comment],
        )?;
        let n = 1 + rnd(4);
        let mut used = Vec::new();
        for _ in 0..n {
            let p = 1 + rnd(products.len() as u64);
            if used.contains(&p) {
                continue;
            }
            used.push(p);
            tx.execute("INSERT INTO order_items VALUES (?1, ?2, ?3)", params![o as i64, p as i64, (1 + rnd(3)) as i64])?;
        }
    }
    tx.commit()?;
    println!("Done: {path}");
    Ok(())
}
