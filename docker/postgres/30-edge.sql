-- Schema edge: cases where database clients usually break.
SET client_encoding = 'UTF8';

-- Table without a primary key, with exact duplicate rows: editing must refuse or be careful.
CREATE TABLE edge.no_pk_log (
    logged_at timestamp NOT NULL,
    level     text NOT NULL,
    message   text
);
INSERT INTO edge.no_pk_log VALUES
    ('2025-05-01 10:00:00', 'INFO',  'Сервис запущен'),
    ('2025-05-01 10:00:00', 'INFO',  'Сервис запущен'),
    ('2025-05-01 10:05:00', 'WARN',  'Медленный запрос'),
    ('2025-05-01 10:07:00', 'ERROR', NULL),
    ('2025-05-01 10:07:00', 'ERROR', NULL);

-- Names that need quoting: case, spaces, reserved words, Cyrillic.
CREATE TABLE edge."Mixed Case Table" (
    "Id"                integer PRIMARY KEY,
    "UserName"          text,
    "select"            text,
    "from"              integer,
    "column with space" text,
    "Колонка"           text,
    "quote""inside"     text
);
INSERT INTO edge."Mixed Case Table" VALUES
    (1, 'Alice', 'SELECT * FROM t', 10, 'a b c', 'значение', 'x"y'),
    (2, 'Bob',   'DROP TABLE t; --', 20, '  пробелы по краям  ', NULL, ''''),
    (3, NULL,    NULL, NULL, NULL, NULL, NULL);

CREATE TABLE edge."order" (
    id      integer PRIMARY KEY,
    "group" text,
    "desc"  text,
    "limit" integer
);
INSERT INTO edge."order" VALUES (1, 'A', 'первый', 10), (2, 'B', 'второй', 20);

CREATE TABLE edge."Сотрудники" (
    "ид"          integer PRIMARY KEY,
    "Имя"         text NOT NULL,
    "Должность"   text,
    "Зарплата"    numeric(12,2),
    "Дата приёма" date
);
INSERT INTO edge."Сотрудники" VALUES
    (1, 'Анна Иванова',   'Аналитик',    450000.00, '2023-02-01'),
    (2, 'Борис Петров',   'Разработчик', 780000.50, '2021-09-15'),
    (3, 'Ксения Попова',  NULL,          NULL,      NULL);

-- Same name as public.customers, but different columns: checks search_path and schema selection.
CREATE TABLE edge.customers (
    id   integer PRIMARY KEY,
    code text NOT NULL,
    note text
);
INSERT INTO edge.customers VALUES
    (1, 'EDGE-1', 'Это edge.customers, а не public.customers'),
    (2, 'EDGE-2', NULL);

-- Wide table: 80 text columns, 100 rows.
DO $$
DECLARE cols text;
BEGIN
    SELECT string_agg(format('c%s text', lpad(i::text, 2, '0')), ', ' ORDER BY i)
      INTO cols FROM generate_series(1, 80) i;
    EXECUTE format('CREATE TABLE edge.wide_table (id integer PRIMARY KEY, %s)', cols);
    SELECT string_agg(format('''r'' || n || ''c%s''', lpad(i::text, 2, '0')), ', ' ORDER BY i)
      INTO cols FROM generate_series(1, 80) i;
    EXECUTE format('INSERT INTO edge.wide_table SELECT n, %s FROM generate_series(1, 100) n', cols);
END $$;

-- Large table: 200,000 rows — paged reading, counting, cancellation, export.
CREATE TABLE edge.big_events (
    id          bigint PRIMARY KEY,
    created_at  timestamptz NOT NULL,
    level       text NOT NULL,
    user_id     integer,
    duration_ms integer,
    amount      numeric(12,2),
    message     text
);
INSERT INTO edge.big_events
SELECT n,
       timestamptz '2025-01-01 00:00:00+00' + n * interval '13 seconds',
       (ARRAY['DEBUG','INFO','INFO','INFO','WARN','ERROR'])[1 + (n*7) % 6],
       CASE WHEN n % 50 = 0 THEN NULL ELSE 1 + (n*7919) % 500 END,
       (n*97) % 5000,
       ((n*7919) % 1000000) / 100.0,
       'Событие №' || n || CASE WHEN n % 1000 = 0 THEN E'\nс переводом строки' ELSE '' END
FROM generate_series(1, 200000) AS n;
CREATE INDEX big_events_created_at ON edge.big_events(created_at);
CREATE INDEX big_events_user_level ON edge.big_events(user_id, level) WHERE level <> 'DEBUG';

-- Very long and "invisible" values.
CREATE TABLE edge.long_values (
    id    integer PRIMARY KEY,
    label text NOT NULL,
    value text
);
INSERT INTO edge.long_values VALUES
    (1,  '1 000 000 символов одной строкой', repeat('0123456789', 100000)),
    (2,  '1000 строк',                     (SELECT string_agg('Строка ' || n, E'\n') FROM generate_series(1, 1000) n)),
    (3,  '≈100 000 символов кириллицы',    repeat('Съешь же ещё этих мягких французских булок. ', 2300)),
    (4,  'пустая строка',                  ''),
    (5,  'NULL',                           NULL),
    (6,  'только пробелы',                 '     '),
    (7,  'управляющие символы',            E'a\x01b\x07c\x1bd\x7fe'),
    (8,  'невидимые символы',              E'zero​width nbsp﻿bom'),
    (9,  'эмодзи и флаги',                 '👨‍👩‍👧‍👦 🇰🇿 🇷🇺 👍🏽 🏳️‍🌈'),
    (10, 'RTL',                            'مرحبا بالعالم — שלום עולם'),
    (11, 'комбинируемые символы',          E'й = й, ё = ё'),
    (12, 'строка-«SQL»',                   E'''; DROP TABLE edge.long_values; --');

-- Generated column and identity ALWAYS: they cannot be written to.
CREATE TABLE edge.generated_cols (
    id    integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    price numeric(10,2) NOT NULL,
    qty   integer NOT NULL DEFAULT 1,
    total numeric(12,2) GENERATED ALWAYS AS (price * qty) STORED
);
INSERT INTO edge.generated_cols (price, qty) VALUES (10.50, 3), (99.99, 1), (0.01, 1000);

-- Trigger changes the row on UPDATE: after an edit new version/updated_at must appear in the table.
CREATE TABLE edge.audited (
    id         integer PRIMARY KEY,
    title      text NOT NULL,
    version    integer NOT NULL DEFAULT 1,
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE FUNCTION edge.touch_audited() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.version := OLD.version + 1;
    NEW.updated_at := now();
    RETURN NEW;
END $$;
CREATE TRIGGER audited_touch BEFORE UPDATE ON edge.audited
    FOR EACH ROW EXECUTE FUNCTION edge.touch_audited();
INSERT INTO edge.audited (id, title) VALUES (1, 'Первая'), (2, 'Вторая'), (3, 'Третья');

-- Trigger refuses edits of locked rows: a server error in the middle of a batch of changes.
CREATE TABLE edge.locked_rows (
    id     integer PRIMARY KEY,
    title  text NOT NULL,
    locked boolean NOT NULL DEFAULT false
);
CREATE FUNCTION edge.reject_locked() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF OLD.locked THEN
        RAISE EXCEPTION 'Строка % заблокирована', OLD.id
            USING HINT = 'Снимите флаг locked — тогда правка пройдёт';
    END IF;
    -- on DELETE NEW is empty, OLD confirms the row
    IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER locked_rows_guard BEFORE UPDATE OR DELETE ON edge.locked_rows
    FOR EACH ROW EXECUTE FUNCTION edge.reject_locked();
INSERT INTO edge.locked_rows VALUES (1, 'Можно править', false), (2, 'Заблокирована', true), (3, 'Можно править', false);

-- Foreign keys: cascading delete and a self-reference.
CREATE TABLE edge.departments (
    id   integer PRIMARY KEY,
    name text NOT NULL UNIQUE
);
INSERT INTO edge.departments VALUES
    (1, 'Разработка'), (2, 'Аналитика'), (3, 'Продажи'), (4, 'Поддержка'), (5, 'Бухгалтерия');

CREATE TABLE edge.employees (
    id            integer PRIMARY KEY,
    department_id integer NOT NULL REFERENCES edge.departments(id) ON DELETE CASCADE,
    manager_id    integer REFERENCES edge.employees(id) ON DELETE SET NULL,
    full_name     text NOT NULL,
    hired_on      date NOT NULL,
    salary        numeric(12,2) CHECK (salary > 0)
);
INSERT INTO edge.employees
SELECT n,
       1 + n % 5,
       CASE WHEN n <= 5 THEN NULL ELSE 1 + (n - 1) % 5 END,
       (ARRAY['Анна','Борис','Виктор','Галина','Дмитрий','Елена','Жанна','Игорь','Ксения','Олег'])[1 + (n*3) % 10]
       || ' ' ||
       (ARRAY['Иванов','Петров','Сидоров','Смирнов','Кузнецов','Попов','Соколов','Лебедев'])[1 + (n*5) % 8]
       || CASE WHEN (n*3) % 10 IN (0, 3, 5, 6, 8) THEN 'а' ELSE '' END,
       date '2020-01-01' + (n*53) % 2000,
       200000 + (n*7919) % 600000
FROM generate_series(1, 50) AS n
ORDER BY n;

-- UUID in the primary key (deterministic values: md5 of the row number).
CREATE TABLE edge.uuid_pk (
    id    uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    title text NOT NULL
);
INSERT INTO edge.uuid_pk SELECT md5('row' || n)::uuid, 'Строка ' || n FROM generate_series(1, 5) n;

-- Partitioned table: only the parent is visible in the navigator, partitions are hidden.
CREATE TABLE edge.measurements (
    id      bigint GENERATED ALWAYS AS IDENTITY,
    logdate date NOT NULL,
    sensor  text NOT NULL,
    value   double precision,
    PRIMARY KEY (id, logdate)
) PARTITION BY RANGE (logdate);
CREATE TABLE edge.measurements_2025_h1 PARTITION OF edge.measurements FOR VALUES FROM ('2025-01-01') TO ('2025-07-01');
CREATE TABLE edge.measurements_2025_h2 PARTITION OF edge.measurements FOR VALUES FROM ('2025-07-01') TO ('2026-01-01');
CREATE TABLE edge.measurements_default PARTITION OF edge.measurements DEFAULT;
INSERT INTO edge.measurements (logdate, sensor, value)
SELECT date '2025-01-01' + n % 400,
       (ARRAY['t1','t2','h1'])[1 + n % 3],
       round(20 + (n % 100) / 10.0, 1)
FROM generate_series(1, 5000) AS n;

-- Foreign table (postgres_fdw points into this same database): the "foreign table" object type.
CREATE EXTENSION postgres_fdw;
CREATE SERVER loopback FOREIGN DATA WRAPPER postgres_fdw
    OPTIONS (host '/var/run/postgresql', port '5432', dbname 'rowjoin_test');
CREATE USER MAPPING FOR rowjoin SERVER loopback OPTIONS (user 'rowjoin');
CREATE FOREIGN TABLE edge.remote_customers (
    id    integer,
    name  text,
    email text,
    city  text
) SERVER loopback OPTIONS (schema_name 'public', table_name 'customers');

-- Empty table.
CREATE TABLE edge.empty_table (
    id         integer PRIMARY KEY,
    title      text,
    created_at timestamptz DEFAULT now()
);

-- Slow queries to check cancellation: SELECT * FROM edge.slow_view takes 30 seconds.
CREATE VIEW edge.slow_view AS SELECT 1 AS x FROM pg_sleep(30);

CREATE FUNCTION edge.customer_orders(p_customer integer)
RETURNS TABLE (order_id integer, ordered_at timestamp, status public.order_status, total numeric)
LANGUAGE sql STABLE AS $$
    SELECT t.order_id, t.ordered_at, t.status, t.total
    FROM public.order_totals t
    JOIN public.orders o ON o.id = t.order_id
    WHERE o.customer_id = p_customer
    ORDER BY t.ordered_at
$$;

-- Reports: views with Cyrillic names.
CREATE VIEW "Отчёты"."Выручка по месяцам" AS
SELECT to_char(date_trunc('month', o.ordered_at), 'YYYY-MM') AS "Месяц",
       count(DISTINCT o.id) AS "Заказов",
       sum(oi.qty * p.price) AS "Выручка"
FROM public.orders o
JOIN public.order_items oi ON oi.order_id = o.id
JOIN public.products p ON p.id = oi.product_id
WHERE o.status <> 'cancelled'
GROUP BY 1
ORDER BY 1;

CREATE VIEW "Отчёты"."Клиенты по городам" AS
SELECT coalesce(city, '(не указан)') AS "Город", count(*) AS "Клиентов"
FROM public.customers
GROUP BY 1
ORDER BY 2 DESC, 1;

ANALYZE;
