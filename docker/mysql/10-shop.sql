-- Demo shop in the rowjoin_test database: the same structure and data as in PostgreSQL (public).
SET NAMES utf8mb4;
USE rowjoin_test;

CREATE TABLE customers (
    id         INT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    name       VARCHAR(100) NOT NULL,
    email      VARCHAR(255) UNIQUE,
    city       VARCHAR(100),
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
) ENGINE=InnoDB COMMENT='Клиенты (500 строк, у каждого десятого город не указан)';

CREATE TABLE products (
    id       INT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    title    VARCHAR(200) NOT NULL,
    category VARCHAR(100) NOT NULL,
    price    DECIMAL(10,2) NOT NULL CHECK (price >= 0),
    in_stock BOOLEAN NOT NULL DEFAULT TRUE
) ENGINE=InnoDB;

CREATE TABLE orders (
    id          INT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    customer_id INT NOT NULL,
    ordered_at  DATETIME NOT NULL,
    status      ENUM('new','paid','shipped','delivered','cancelled') NOT NULL DEFAULT 'new',
    comment     TEXT,
    KEY idx_orders_customer (customer_id),
    KEY idx_orders_status_date (status, ordered_at),
    CONSTRAINT fk_orders_customer FOREIGN KEY (customer_id) REFERENCES customers(id)
) ENGINE=InnoDB;

CREATE TABLE order_items (
    order_id   INT NOT NULL,
    product_id INT NOT NULL,
    qty        INT NOT NULL CHECK (qty > 0),
    PRIMARY KEY (order_id, product_id),
    CONSTRAINT fk_items_order   FOREIGN KEY (order_id)   REFERENCES orders(id) ON DELETE CASCADE,
    CONSTRAINT fk_items_product FOREIGN KEY (product_id) REFERENCES products(id)
) ENGINE=InnoDB;

INSERT INTO customers (id, name, email, city, created_at)
SELECT n,
       CONCAT(ELT(1 + (n*7) % 10, 'Анна','Борис','Виктор','Галина','Дмитрий','Елена','Жанна','Игорь','Ксения','Олег'),
              ' ',
              ELT(1 + (n*13) % 8, 'Иванов','Петров','Сидоров','Смирнов','Кузнецов','Попов','Соколов','Лебедев'),
              CASE WHEN (n*7) % 10 IN (0, 3, 5, 6, 8) THEN 'а' ELSE '' END),
       CONCAT('user', n, '@example.com'),
       CASE WHEN n % 10 = 0 THEN NULL
            ELSE ELT(1 + (n*3) % 7, 'Алматы','Астана','Москва','Казань','Новосибирск','Шымкент','Минск') END,
       TIMESTAMP('2025-01-01 09:00:00') + INTERVAL ((n*37) % 600) DAY + INTERVAL ((n*17) % 600) MINUTE
FROM _seq WHERE n <= 500;

INSERT INTO products (id, title, category, price, in_stock) VALUES
    (1,  'Ноутбук 14"',                 'Электроника', 899.00, TRUE),
    (2,  'Мышь беспроводная',           'Электроника',  24.50, TRUE),
    (3,  'Клавиатура механическая',     'Электроника', 119.00, TRUE),
    (4,  'Монитор 27"',                 'Электроника', 329.99, FALSE),
    (5,  'Кофе в зёрнах 1 кг',          'Продукты',     18.40, TRUE),
    (6,  'Чай зелёный',                 'Продукты',      6.75, TRUE),
    (7,  'Рюкзак городской',            'Аксессуары',   59.00, TRUE),
    (8,  'Термокружка',                 'Аксессуары',   21.00, TRUE),
    (9,  'Книга «Rust для начинающих»', 'Книги',        35.00, TRUE),
    (10, 'Настольная лампа',            'Дом',          42.90, TRUE);

INSERT INTO orders (id, customer_id, ordered_at, status, comment)
SELECT n,
       1 + (n*7919) % 500,
       TIMESTAMP('2025-03-01 00:00:00') + INTERVAL ((n*104729) % 864000) MINUTE,
       ELT(1 + (n*31) % 5, 'new','paid','shipped','delivered','cancelled'),
       CASE n % 8 WHEN 0 THEN 'Позвонить перед доставкой'
                  WHEN 1 THEN 'Оставить у двери.\nДомофон не работает' END
FROM _seq WHERE n <= 3000;

-- 1–4 items per order, products do not repeat within an order.
INSERT INTO order_items (order_id, product_id, qty)
SELECT s.n, 1 + (s.n*3 + j.j*7) % 10, 1 + (s.n + j.j) % 3
FROM _seq s
JOIN (SELECT 0 AS j UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3) j ON j.j <= s.n % 4
WHERE s.n <= 3000;

CREATE VIEW order_totals AS
SELECT o.id AS order_id, c.name AS customer, o.status, o.ordered_at,
       SUM(oi.qty * p.price) AS total
FROM orders o
JOIN customers c ON c.id = o.customer_id
JOIN order_items oi ON oi.order_id = o.id
JOIN products p ON p.id = oi.product_id
GROUP BY o.id, c.name, o.status, o.ordered_at;

-- MySQL has no materialized views — a regular view with the same meaning.
CREATE VIEW daily_revenue AS
SELECT DATE(o.ordered_at) AS day,
       COUNT(DISTINCT o.id) AS orders,
       SUM(oi.qty * p.price) AS revenue
FROM orders o
JOIN order_items oi ON oi.order_id = o.id
JOIN products p ON p.id = oi.product_id
WHERE o.status <> 'cancelled'
GROUP BY DATE(o.ordered_at);

-- Procedure with two result sets.
DELIMITER //
CREATE PROCEDURE top_customers(IN lim INT)
BEGIN
    SELECT c.id, c.name, COUNT(o.id) AS orders
    FROM customers c
    JOIN orders o ON o.customer_id = c.id
    GROUP BY c.id, c.name
    ORDER BY orders DESC, c.id
    LIMIT lim;
    SELECT COUNT(*) AS total_customers FROM customers;
END//
DELIMITER ;
