-- Schema types: one column per common PostgreSQL type.
-- Rows: ordinary values, all NULL, minimums/special values, special characters, large values.
SET client_encoding = 'UTF8';

CREATE TYPE types.mood AS ENUM ('😀 рад', 'нейтрально', 'грустно');
CREATE DOMAIN types.email AS text CHECK (VALUE ~ '^[^@\s]+@[^@\s]+$');
CREATE TYPE types.address AS (city text, street text, house integer);

CREATE TABLE types.all_types (
    id            integer PRIMARY KEY,
    note          text,
    c_smallint    smallint,
    c_integer     integer,
    c_bigint      bigint,
    c_numeric     numeric(20,6),
    c_numeric_any numeric,
    c_real        real,
    c_double      double precision,
    c_money       money,
    c_bool        boolean,
    c_char        char(5),
    c_varchar     varchar(20),
    c_text        text,
    c_bytea       bytea,
    c_date        date,
    c_time        time,
    c_timetz      timetz,
    c_timestamp   timestamp(6),
    c_timestamptz timestamptz,
    c_interval    interval,
    c_uuid        uuid,
    c_json        json,
    c_jsonb       jsonb,
    c_xml         xml,
    c_inet        inet,
    c_cidr        cidr,
    c_macaddr     macaddr,
    c_int_array   integer[],
    c_text_array  text[],
    c_2d_array    integer[][],
    c_int4range   int4range,
    c_tsrange     tsrange,
    c_point       point,
    c_bit         bit(8),
    c_varbit      bit varying(16),
    c_tsvector    tsvector,
    c_enum        types.mood,
    c_domain      types.email,
    c_composite   types.address,
    c_oid         oid
);

INSERT INTO types.all_types VALUES (
    1, 'обычные значения',
    42, 100000, 9000000000, 12345.678900, 3.14159265358979323846264338327950288,
    1.5, 2.718281828459045, 1234.56, true,
    'abc', 'Привет', 'Обычный текст на русском',
    '\xDEADBEEF',
    '2025-06-15', '13:45:30.123456', '13:45:30+05',
    '2025-06-15 13:45:30.123456', '2025-06-15 13:45:30.123456+05',
    '1 year 2 mons 3 days 04:05:06.789',
    'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11',
    '{"a": 1, "b": [1, 2, 3]}',
    '{"имя": "Анна", "теги": ["x", "y"], "вложено": {"k": null}}',
    '<root><item id="1">Текст</item></root>',
    '192.168.1.10/24', '10.0.0.0/8', '08:00:2b:01:02:03',
    '{1,2,3}', '{"раз","два, три","с \"кавычкой\"",NULL}', '{{1,2},{3,4}}',
    '[1,10)', '[2025-01-01,2025-12-31)',
    '(1.5,-2.25)', B'10101010', B'101',
    to_tsvector('russian', 'Быстрая коричневая лиса прыгает через ленивую собаку'),
    '😀 рад', 'anna@example.com', ROW('Алматы', 'Абая', 10), 12345
);

INSERT INTO types.all_types (id, note) VALUES (2, 'все NULL');

INSERT INTO types.all_types VALUES (
    3, 'минимумы и особые значения',
    -32768, -2147483648, -9223372036854775808, -99999999999999.999999, 'NaN',
    '-Infinity', 'Infinity', -92233720368547758.08, false,
    '', '', '',
    '\x',
    'infinity', '24:00:00', '00:00:00-12',
    '-infinity', 'infinity',
    '-178000000 years',
    '00000000-0000-0000-0000-000000000000',
    'null', '[]', '<a/>',
    '::1', '2001:db8::/32', 'ff:ff:ff:ff:ff:ff',
    '{}', '{}', '{}',
    'empty', '(,)',
    '(0,0)', B'00000000', B'',
    '',
    'грустно', 'x@y', ROW(NULL, NULL, NULL), 0
);

INSERT INTO types.all_types (id, note, c_smallint, c_integer, c_bigint, c_numeric, c_numeric_any,
                             c_real, c_double, c_money, c_text, c_varchar, c_bytea, c_jsonb, c_text_array)
VALUES (
    4, 'максимумы и спецсимволы',
    32767, 2147483647, 9223372036854775807, 99999999999999.999999, 0.000000000000000000000000000001,
    3.4e38, 1e308, 92233720368547758.07,
    E'Табуляция:\tконец\r\nCRLF-строка\nLF-строка \\ обратный слэш ''апостроф'' "кавычки" 👨‍👩‍👧‍👦 🇰🇿 مرحبا שלום',
    'emoji 👍🏽 и 🇰🇿',
    '\x00010203fffe00',
    '{"esc": "A\n", "число": 1e300, "пусто": ""}',
    ARRAY[E'с\nпереводом', 'с,запятой', 'с{скобкой}', '', NULL]
);

INSERT INTO types.all_types (id, note, c_numeric_any, c_text, c_bytea, c_jsonb, c_int_array, c_xml)
VALUES (
    5, 'большие значения',
    power(10::numeric, 200),
    repeat('Длинная строка. ', 2000),
    decode(repeat('ab', 5000), 'hex'),
    (SELECT jsonb_agg(jsonb_build_object('n', g, 'квадрат', g * g)) FROM generate_series(1, 1000) g),
    ARRAY(SELECT generate_series(1, 500)),
    (SELECT xmlelement(name list, xmlagg(xmlelement(name item, g))) FROM generate_series(1, 300) g)
);
