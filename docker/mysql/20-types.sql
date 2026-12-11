-- Database rowjoin_types: one column per common MySQL/MariaDB type.
SET NAMES utf8mb4;
SET SESSION group_concat_max_len = 1000000;
USE rowjoin_types;

CREATE TABLE all_types (
    id            INT NOT NULL PRIMARY KEY,
    note          VARCHAR(100),
    c_tinyint     TINYINT,
    c_tinyint_u   TINYINT UNSIGNED,
    c_smallint    SMALLINT,
    c_mediumint   MEDIUMINT,
    c_int         INT,
    c_bigint      BIGINT,
    c_bigint_u    BIGINT UNSIGNED,
    c_decimal     DECIMAL(20,6),
    c_float       FLOAT,
    c_double      DOUBLE,
    c_bit         BIT(8),
    c_bool        BOOLEAN,
    c_char        CHAR(5),
    c_varchar     VARCHAR(20),
    c_text        TEXT,
    c_mediumtext  MEDIUMTEXT,
    c_binary      BINARY(4),
    c_varbinary   VARBINARY(16),
    c_blob        BLOB,
    c_date        DATE,
    c_time        TIME(6),
    c_datetime    DATETIME(6),
    c_timestamp   TIMESTAMP(3) NULL DEFAULT NULL,
    c_year        YEAR,
    c_enum        ENUM('😀 рад','нейтрально','грустно'),
    c_set         SET('red','green','blue'),
    c_json        JSON,
    c_point       POINT,
    c_uuid_bin    BINARY(16)
) ENGINE=InnoDB;

INSERT INTO all_types VALUES (
    1, 'обычные значения',
    100, 200, -1234, 8000000, 42, 9000000000, 123,
    12345.678900, 1.5, 2.718281828459045, b'10101010', TRUE,
    'abc', 'Привет', 'Обычный текст на русском', 'Средний текст',
    0xDEADBEEF, 0x00FF00FF, 0x89504E470D0A1A0A0000000D49484452,
    '2025-06-15', '13:45:30.123456', '2025-06-15 13:45:30.123456', '2025-06-15 13:45:30.123', 2025,
    '😀 рад', 'red,blue',
    '{"имя": "Анна", "теги": ["x", "y"], "вложено": {"k": null}}',
    ST_GeomFromText('POINT(76.95 43.25)'),
    UNHEX(REPLACE('a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', '-', ''))
);

INSERT INTO all_types (id, note) VALUES (2, 'все NULL');

INSERT INTO all_types VALUES (
    3, 'минимумы',
    -128, 0, -32768, -8388608, -2147483648, -9223372036854775808, 0,
    -99999999999999.999999, -3.4e38, -1.7976931348623157e308, b'00000000', FALSE,
    '', '', '', '',
    0x00000000, '', '',
    '1000-01-01', '-838:59:59.000000', '1000-01-01 00:00:00.000000', '1970-01-01 00:00:01.000', 1901,
    'грустно', '',
    '[]',
    ST_GeomFromText('POINT(0 0)'),
    0x00000000000000000000000000000000
);

INSERT INTO all_types VALUES (
    4, 'максимумы',
    127, 255, 32767, 8388607, 2147483647, 9223372036854775807, 18446744073709551615,
    99999999999999.999999, 3.4e38, 1.7976931348623157e308, b'11111111', TRUE,
    'zzzzz', 'ровно двадцать симв.', 'z', 'z',
    0xFFFFFFFF, 0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF, 0xFF,
    '9999-12-31', '838:59:59.000000', '9999-12-31 23:59:59.999999', '2038-01-19 03:14:07.999', 2155,
    'нейтрально', 'red,green,blue',
    '{"esc": "\\u0041", "число": 1e300, "пусто": ""}',
    ST_GeomFromText('POINT(-180 90)'),
    0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF
);

INSERT INTO all_types (id, note, c_text, c_varchar, c_varbinary, c_blob)
VALUES (
    5, 'спецсимволы',
    'Табуляция:\tконец\r\nCRLF-строка\nLF-строка \\ обратный слэш \'апостроф\' "кавычки" 👨‍👩‍👧‍👦 🇰🇿 مرحبا שלום',
    'emoji 👍🏽 и 🇰🇿',
    0x00010203FFFE00,
    CONCAT('до', CHAR(0), 'после')
);

INSERT INTO all_types (id, note, c_mediumtext, c_blob, c_json)
VALUES (
    6, 'большие значения',
    REPEAT('Длинная строка. ', 2000),
    UNHEX(REPEAT('AB', 5000)),
    (SELECT CONCAT('[', GROUP_CONCAT(CONCAT('{"n": ', n, ', "квадрат": ', n * n, '}') ORDER BY n), ']')
     FROM rowjoin_test._seq WHERE n <= 1000)
);

-- "Zero" dates: the server accepts them only without NO_ZERO_DATE / NO_ZERO_IN_DATE.
SET SESSION sql_mode = '';
INSERT INTO all_types (id, note, c_date, c_datetime, c_year)
VALUES (7, 'нулевые даты', '0000-00-00', '0000-00-00 00:00:00', 0);
SET SESSION sql_mode = DEFAULT;
