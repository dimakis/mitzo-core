-- Run once, as a PostgreSQL administrator, after the gateway's provision.sql
-- (apps/gateway/migrations/provision.sql): the gateway's role must exist,
-- because the services' store is readable by it and by nothing else.
--
--   psql -v ON_ERROR_STOP=1 -d mitzo -f provision.sql
--
-- One role and one schema it owns. The role logs in over the local socket
-- (peer or trust authentication for the operating-system user that runs the
-- services process); it has no password here. The services process applies
-- its migrations itself, as that role, when it starts.
--
-- The gateway's role reads this schema and never writes it, and the
-- services' role has no right at all on the gateway's schema: the split of
-- the two stores is enforced by the database, not by convention
-- (application spec, sections 3.4 and 3.5). The services' role is granted
-- nothing on the gateway's schema, so no statement here names it; the
-- default privileges below make every table this role later creates
-- readable by the gateway's role.

CREATE ROLE mitzo_services LOGIN;
CREATE SCHEMA services AUTHORIZATION mitzo_services;

SET ROLE mitzo_services;
GRANT USAGE ON SCHEMA services TO mitzo_gateway;
ALTER DEFAULT PRIVILEGES IN SCHEMA services GRANT SELECT ON TABLES TO mitzo_gateway;
RESET ROLE;
