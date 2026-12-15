-- Run once, as a PostgreSQL administrator, before the gateway's first start:
-- one role and one schema it owns. The gateway applies its migration itself,
-- as that role, when it starts.
--
--   psql -v ON_ERROR_STOP=1 -d mitzo -f provision.sql
--
-- The role logs in over the local socket (peer or trust authentication for
-- the operating-system user that runs the gateway); it has no password here.

CREATE ROLE mitzo_gateway LOGIN;
CREATE SCHEMA gateway AUTHORIZATION mitzo_gateway;
