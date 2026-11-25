-- Run once as postgres on the database server. The server creates and
-- updates its tables itself (migrations run at start).
--   sudo -u postgres psql -v ON_ERROR_STOP=1 -f setup-db.sql
CREATE ROLE raye_community LOGIN;
CREATE DATABASE raye_community OWNER raye_community ENCODING 'UTF8' TEMPLATE template0;
REVOKE ALL ON DATABASE raye_community FROM PUBLIC;
