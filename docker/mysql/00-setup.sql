-- Shared scripts for MySQL 8.4, MariaDB 11.8 and MySQL 5.7 (legacy profile).
-- Run once on the container's first start, as root, default database is rowjoin_test.
-- That is why there are no CTEs, window functions or expressions in DEFAULT here: MySQL 5.7 lacks them.
SET NAMES utf8mb4;

ALTER DATABASE rowjoin_test CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
CREATE DATABASE rowjoin_types CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
CREATE DATABASE rowjoin_edge  CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
CREATE DATABASE rowjoin_empty CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
CREATE DATABASE `Отчёты`      CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;

-- rowjoin is already created by the image and has all rights on rowjoin_test.
GRANT ALL PRIVILEGES ON rowjoin_types.* TO 'rowjoin'@'%';
GRANT ALL PRIVILEGES ON rowjoin_edge.*  TO 'rowjoin'@'%';
GRANT ALL PRIVILEGES ON rowjoin_empty.* TO 'rowjoin'@'%';
GRANT ALL PRIVILEGES ON `Отчёты`.*      TO 'rowjoin'@'%';

-- Read-only user.
CREATE USER 'rowjoin_ro'@'%' IDENTIFIED BY 'rowjoin_ro';
GRANT SELECT, SHOW VIEW ON rowjoin_test.*  TO 'rowjoin_ro'@'%';
GRANT SELECT, SHOW VIEW ON rowjoin_types.* TO 'rowjoin_ro'@'%';
GRANT SELECT, SHOW VIEW ON rowjoin_edge.*  TO 'rowjoin_ro'@'%';
GRANT SELECT, SHOW VIEW ON `Отчёты`.*      TO 'rowjoin_ro'@'%';

-- Helper sequence 1..200000 for data generation (dropped in 99-cleanup.sql).
CREATE TABLE rowjoin_test._digits (d TINYINT NOT NULL PRIMARY KEY);
INSERT INTO rowjoin_test._digits VALUES (0), (1), (2), (3), (4), (5), (6), (7), (8), (9);
CREATE TABLE rowjoin_test._seq (n INT NOT NULL PRIMARY KEY);
INSERT INTO rowjoin_test._seq (n)
SELECT 1 + a.d + 10*b.d + 100*c.d + 1000*e.d + 10000*f.d + 100000*g.d
FROM rowjoin_test._digits a, rowjoin_test._digits b, rowjoin_test._digits c,
     rowjoin_test._digits e, rowjoin_test._digits f, rowjoin_test._digits g
WHERE g.d < 2;
