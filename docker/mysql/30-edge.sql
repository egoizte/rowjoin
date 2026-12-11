-- Database rowjoin_edge: cases where database clients usually break.
SET NAMES utf8mb4;
SET SESSION group_concat_max_len = 1000000;
USE rowjoin_edge;

-- Table without a primary key, with exact duplicate rows.
CREATE TABLE no_pk_log (
    logged_at DATETIME NOT NULL,
    level     VARCHAR(10) NOT NULL,
    message   TEXT
) ENGINE=InnoDB;
INSERT INTO no_pk_log VALUES
    ('2025-05-01 10:00:00', 'INFO',  'Сервис запущен'),
    ('2025-05-01 10:00:00', 'INFO',  'Сервис запущен'),
    ('2025-05-01 10:05:00', 'WARN',  'Медленный запрос'),
    ('2025-05-01 10:07:00', 'ERROR', NULL),
    ('2025-05-01 10:07:00', 'ERROR', NULL);

-- MyISAM does not support transactions: RowJoin must refuse edits from the table.
CREATE TABLE legacy_myisam (
    id    INT NOT NULL PRIMARY KEY,
    title VARCHAR(100) NOT NULL
) ENGINE=MyISAM;
INSERT INTO legacy_myisam VALUES (1, 'Старая таблица'), (2, 'Без транзакций');

-- Names that need backticks.
CREATE TABLE `Mixed Case Table` (
    `Id`                INT NOT NULL PRIMARY KEY,
    `UserName`          VARCHAR(50),
    `select`            VARCHAR(100),
    `from`              INT,
    `column with space` VARCHAR(100),
    `Колонка`           VARCHAR(100),
    `back``tick`        VARCHAR(10)
) ENGINE=InnoDB;
INSERT INTO `Mixed Case Table` VALUES
    (1, 'Alice', 'SELECT * FROM t', 10, 'a b c', 'значение', 'x`y'),
    (2, 'Bob',   'DROP TABLE t; --', 20, '  пробелы по краям  ', NULL, '\''),
    (3, NULL,    NULL, NULL, NULL, NULL, NULL);

CREATE TABLE `order` (
    id      INT NOT NULL PRIMARY KEY,
    `group` VARCHAR(10),
    `desc`  VARCHAR(50),
    `limit` INT
) ENGINE=InnoDB;
INSERT INTO `order` VALUES (1, 'A', 'первый', 10), (2, 'B', 'второй', 20);

CREATE TABLE `Сотрудники` (
    `ид`          INT NOT NULL PRIMARY KEY,
    `Имя`         VARCHAR(100) NOT NULL,
    `Должность`   VARCHAR(100),
    `Зарплата`    DECIMAL(12,2),
    `Дата приёма` DATE
) ENGINE=InnoDB;
INSERT INTO `Сотрудники` VALUES
    (1, 'Анна Иванова',  'Аналитик',    450000.00, '2023-02-01'),
    (2, 'Борис Петров',  'Разработчик', 780000.50, '2021-09-15'),
    (3, 'Ксения Попова', NULL,          NULL,      NULL);

-- Same name as rowjoin_test.customers, but different columns.
CREATE TABLE customers (
    id   INT NOT NULL PRIMARY KEY,
    code VARCHAR(20) NOT NULL,
    note VARCHAR(200)
) ENGINE=InnoDB;
INSERT INTO customers VALUES
    (1, 'EDGE-1', 'Это rowjoin_edge.customers, а не rowjoin_test.customers'),
    (2, 'EDGE-2', NULL);

-- Wide table: 80 text columns, 100 rows.
-- VARCHAR(20): 80 columns of VARCHAR(50) in utf8mb4 do not fit into InnoDB's 8126-byte row limit.
DELIMITER //
CREATE PROCEDURE _make_wide()
BEGIN
    DECLARE i INT DEFAULT 1;
    DECLARE cols TEXT DEFAULT '';
    DECLARE vals TEXT DEFAULT '';
    WHILE i <= 80 DO
        SET cols = CONCAT(cols, ', c', LPAD(i, 2, '0'), ' VARCHAR(20)');
        SET vals = CONCAT(vals, ', CONCAT(''r'', n, ''c', LPAD(i, 2, '0'), ''')');
        SET i = i + 1;
    END WHILE;
    SET @ddl = CONCAT('CREATE TABLE wide_table (id INT NOT NULL PRIMARY KEY', cols, ') ENGINE=InnoDB');
    PREPARE s FROM @ddl; EXECUTE s; DEALLOCATE PREPARE s;
    SET @dml = CONCAT('INSERT INTO wide_table SELECT n', vals, ' FROM rowjoin_test._seq WHERE n <= 100');
    PREPARE s FROM @dml; EXECUTE s; DEALLOCATE PREPARE s;
END//
DELIMITER ;
CALL _make_wide();
DROP PROCEDURE _make_wide;

-- Large table: 200,000 rows.
CREATE TABLE big_events (
    id          BIGINT NOT NULL PRIMARY KEY,
    created_at  DATETIME NOT NULL,
    level       VARCHAR(10) NOT NULL,
    user_id     INT,
    duration_ms INT,
    amount      DECIMAL(12,2),
    message     VARCHAR(200),
    KEY big_events_created_at (created_at),
    KEY big_events_user_level (user_id, level)
) ENGINE=InnoDB;
INSERT INTO big_events
SELECT n,
       TIMESTAMP('2025-01-01 00:00:00') + INTERVAL (n*13) SECOND,
       ELT(1 + (n*7) % 6, 'DEBUG','INFO','INFO','INFO','WARN','ERROR'),
       CASE WHEN n % 50 = 0 THEN NULL ELSE 1 + (n*7919) % 500 END,
       (n*97) % 5000,
       ((n*7919) % 1000000) / 100.0,
       CONCAT('Событие №', n, CASE WHEN n % 1000 = 0 THEN '\nс переводом строки' ELSE '' END)
FROM rowjoin_test._seq;

-- Very long and "invisible" values.
CREATE TABLE long_values (
    id    INT NOT NULL PRIMARY KEY,
    label VARCHAR(100) NOT NULL,
    value LONGTEXT
) ENGINE=InnoDB;
INSERT INTO long_values VALUES
    (1,  '1 000 000 символов одной строкой', REPEAT('0123456789', 100000)),
    (2,  '1000 строк', (SELECT GROUP_CONCAT(CONCAT('Строка ', n) ORDER BY n SEPARATOR '\n')
                        FROM rowjoin_test._seq WHERE n <= 1000)),
    (3,  '≈100 000 символов кириллицы', REPEAT('Съешь же ещё этих мягких французских булок. ', 2300)),
    (4,  'пустая строка', ''),
    (5,  'NULL', NULL),
    (6,  'только пробелы', '     '),
    (7,  'управляющие символы', CONCAT('a', CHAR(1 USING utf8mb4), 'b', CHAR(7 USING utf8mb4), 'c',
                                       CHAR(27 USING utf8mb4), 'd', CHAR(127 USING utf8mb4), 'e')),
    (8,  'невидимые символы', CONCAT('zero', CONVERT(UNHEX('E2808B') USING utf8mb4), 'width',
                                     CONVERT(UNHEX('C2A0') USING utf8mb4), 'nbsp',
                                     CONVERT(UNHEX('EFBBBF') USING utf8mb4), 'bom')),
    (9,  'эмодзи и флаги', '👨‍👩‍👧‍👦 🇰🇿 🇷🇺 👍🏽 🏳️‍🌈'),
    (10, 'RTL', 'مرحبا بالعالم — שלום עולם'),
    (11, 'комбинируемые символы', CONCAT('й = и', CONVERT(UNHEX('CC86') USING utf8mb4),
                                         ', ё = е', CONVERT(UNHEX('CC88') USING utf8mb4))),
    (12, 'строка-«SQL»', '\'; DROP TABLE long_values; --'),
    (13, 'NUL-байт внутри', CONCAT('до', CHAR(0 USING utf8mb4), 'после'));

-- Generated column: it cannot be written to.
CREATE TABLE generated_cols (
    id    INT NOT NULL AUTO_INCREMENT PRIMARY KEY,
    price DECIMAL(10,2) NOT NULL,
    qty   INT NOT NULL DEFAULT 1,
    total DECIMAL(12,2) GENERATED ALWAYS AS (price * qty) STORED
) ENGINE=InnoDB;
INSERT INTO generated_cols (price, qty) VALUES (10.50, 3), (99.99, 1), (0.01, 1000);

-- Trigger changes the row on UPDATE.
CREATE TABLE audited (
    id         INT NOT NULL PRIMARY KEY,
    title      VARCHAR(100) NOT NULL,
    version    INT NOT NULL DEFAULT 1,
    updated_at DATETIME(6) NOT NULL DEFAULT CURRENT_TIMESTAMP(6)
) ENGINE=InnoDB;
CREATE TRIGGER audited_touch BEFORE UPDATE ON audited
    FOR EACH ROW SET NEW.version = OLD.version + 1, NEW.updated_at = CURRENT_TIMESTAMP(6);
INSERT INTO audited (id, title) VALUES (1, 'Первая'), (2, 'Вторая'), (3, 'Третья');

-- Trigger refuses edits of locked rows.
CREATE TABLE locked_rows (
    id     INT NOT NULL PRIMARY KEY,
    title  VARCHAR(100) NOT NULL,
    locked BOOLEAN NOT NULL DEFAULT FALSE
) ENGINE=InnoDB;
DELIMITER //
CREATE TRIGGER locked_rows_guard_upd BEFORE UPDATE ON locked_rows FOR EACH ROW
BEGIN
    IF OLD.locked THEN
        SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'Строка заблокирована: снимите флаг locked';
    END IF;
END//
CREATE TRIGGER locked_rows_guard_del BEFORE DELETE ON locked_rows FOR EACH ROW
BEGIN
    IF OLD.locked THEN
        SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'Строка заблокирована: снимите флаг locked';
    END IF;
END//
DELIMITER ;
INSERT INTO locked_rows VALUES (1, 'Можно править', FALSE), (2, 'Заблокирована', TRUE), (3, 'Можно править', FALSE);

-- Foreign keys: cascading delete and a self-reference.
CREATE TABLE departments (
    id   INT NOT NULL PRIMARY KEY,
    name VARCHAR(100) NOT NULL UNIQUE
) ENGINE=InnoDB;
INSERT INTO departments VALUES
    (1, 'Разработка'), (2, 'Аналитика'), (3, 'Продажи'), (4, 'Поддержка'), (5, 'Бухгалтерия');

CREATE TABLE employees (
    id            INT NOT NULL PRIMARY KEY,
    department_id INT NOT NULL,
    manager_id    INT,
    full_name     VARCHAR(100) NOT NULL,
    hired_on      DATE NOT NULL,
    salary        DECIMAL(12,2) CHECK (salary > 0),
    CONSTRAINT fk_emp_department FOREIGN KEY (department_id) REFERENCES departments(id) ON DELETE CASCADE,
    CONSTRAINT fk_emp_manager    FOREIGN KEY (manager_id)    REFERENCES employees(id)   ON DELETE SET NULL
) ENGINE=InnoDB;
INSERT INTO employees
SELECT n,
       1 + n % 5,
       CASE WHEN n <= 5 THEN NULL ELSE 1 + (n - 1) % 5 END,
       CONCAT(ELT(1 + (n*3) % 10, 'Анна','Борис','Виктор','Галина','Дмитрий','Елена','Жанна','Игорь','Ксения','Олег'),
              ' ',
              ELT(1 + (n*5) % 8, 'Иванов','Петров','Сидоров','Смирнов','Кузнецов','Попов','Соколов','Лебедев'),
              CASE WHEN (n*3) % 10 IN (0, 3, 5, 6, 8) THEN 'а' ELSE '' END),
       DATE('2020-01-01') + INTERVAL ((n*53) % 2000) DAY,
       200000 + (n*7919) % 600000
FROM rowjoin_test._seq
WHERE n <= 50
ORDER BY n;

-- UUID as a string in the primary key — the same values as in PostgreSQL (md5 of the row number).
CREATE TABLE uuid_pk (
    id    CHAR(36) NOT NULL PRIMARY KEY,
    title VARCHAR(100) NOT NULL
) ENGINE=InnoDB;
INSERT INTO uuid_pk
SELECT CONCAT_WS('-', SUBSTR(h, 1, 8), SUBSTR(h, 9, 4), SUBSTR(h, 13, 4), SUBSTR(h, 17, 4), SUBSTR(h, 21, 12)),
       CONCAT('Строка ', n)
FROM (SELECT n, MD5(CONCAT('row', n)) AS h FROM rowjoin_test._seq WHERE n <= 5) t;

-- Partitioned table.
CREATE TABLE measurements (
    id      BIGINT NOT NULL AUTO_INCREMENT,
    logdate DATE NOT NULL,
    sensor  VARCHAR(10) NOT NULL,
    value   DOUBLE,
    PRIMARY KEY (id, logdate)
) ENGINE=InnoDB
PARTITION BY RANGE COLUMNS (logdate) (
    PARTITION p2025h1 VALUES LESS THAN ('2025-07-01'),
    PARTITION p2025h2 VALUES LESS THAN ('2026-01-01'),
    PARTITION pmax    VALUES LESS THAN (MAXVALUE)
);
INSERT INTO measurements (logdate, sensor, value)
SELECT DATE('2025-01-01') + INTERVAL (n % 400) DAY,
       ELT(1 + n % 3, 't1', 't2', 'h1'),
       ROUND(20 + (n % 100) / 10.0, 1)
FROM rowjoin_test._seq
WHERE n <= 5000;

-- Empty table.
CREATE TABLE empty_table (
    id         INT NOT NULL PRIMARY KEY,
    title      VARCHAR(100),
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
) ENGINE=InnoDB;

-- Slow query to check cancellation: SELECT * FROM slow_view takes 30 seconds.
CREATE VIEW slow_view AS SELECT SLEEP(30) AS slept, 1 AS x;

-- Reports: views with Cyrillic names.
CREATE VIEW `Отчёты`.`Выручка по месяцам` AS
SELECT DATE_FORMAT(o.ordered_at, '%Y-%m') AS `Месяц`,
       COUNT(DISTINCT o.id) AS `Заказов`,
       SUM(oi.qty * p.price) AS `Выручка`
FROM rowjoin_test.orders o
JOIN rowjoin_test.order_items oi ON oi.order_id = o.id
JOIN rowjoin_test.products p ON p.id = oi.product_id
WHERE o.status <> 'cancelled'
GROUP BY DATE_FORMAT(o.ordered_at, '%Y-%m')
ORDER BY 1;

CREATE VIEW `Отчёты`.`Клиенты по городам` AS
SELECT COALESCE(city, '(не указан)') AS `Город`, COUNT(*) AS `Клиентов`
FROM rowjoin_test.customers
GROUP BY COALESCE(city, '(не указан)')
ORDER BY 2 DESC, 1;
