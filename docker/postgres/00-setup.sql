-- Runs once on the container's first start (empty volume),
-- as rowjoin (superuser) in the rowjoin_test database.
SET client_encoding = 'UTF8';

-- Empty database: connecting to it, navigator without tables.
CREATE DATABASE rowjoin_empty;

-- Read-only user: permission errors on edits, DDL, transactions.
CREATE ROLE rowjoin_ro LOGIN PASSWORD 'rowjoin_ro';

CREATE SCHEMA types;
COMMENT ON SCHEMA types IS 'Все основные типы PostgreSQL и граничные значения';
CREATE SCHEMA edge;
COMMENT ON SCHEMA edge IS 'Неудобные случаи: без ключа, кавычки в именах, широкие и большие таблицы, триггеры, секции';
CREATE SCHEMA "Отчёты";
