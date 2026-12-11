-- Rights of the read-only user (rowjoin_ro). It will not be able to read the foreign table:
-- it has no user mapping for loopback — that is another error test case.
SET client_encoding = 'UTF8';

GRANT CONNECT ON DATABASE rowjoin_test TO rowjoin_ro;
GRANT USAGE ON SCHEMA public, types, edge, "Отчёты" TO rowjoin_ro;
GRANT SELECT ON ALL TABLES IN SCHEMA public, types, edge, "Отчёты" TO rowjoin_ro;
