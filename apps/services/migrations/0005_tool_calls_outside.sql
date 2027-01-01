-- Tool calls that act outside this store (application spec, section 9,
-- slice 16; src/operations.rs).
--
-- Such a call has a row of services.tool_operations before it is made, with
-- what is asked of the other service in "request" and no answer: "ok" is
-- null. While it stands so, the call may have been applied. It is asked
-- again, with the same request ID, until the service says what became of it.
--
-- No table is made here. tool_operations stays owned.

ALTER TABLE services.tool_operations
    ADD COLUMN IF NOT EXISTS request text,
    ALTER COLUMN ok DROP NOT NULL,
    DROP CONSTRAINT IF EXISTS tool_operations_answered_or_begun,
    ADD CONSTRAINT tool_operations_answered_or_begun
        CHECK (ok IS NOT NULL OR (request IS NOT NULL AND session IS NOT NULL));
