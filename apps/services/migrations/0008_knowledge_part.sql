-- What a new chat is told of the owner's published knowledge (application
-- spec, section 3.7, slice 17; src/knowledge/part.rs).
--
-- knowledge_part: one row, with what the last look at the publication came
-- to: the text and the source revision it was made from, or the code of why
-- there is none. The gateway reads it when a chat opens, and uses it only if
-- it was checked a short time ago. A text that is no longer the latest
-- publication's is replaced, and never kept beside a failure.
--
-- kind: cache

CREATE TABLE IF NOT EXISTS services.knowledge_part (
    one        boolean     PRIMARY KEY DEFAULT true CHECK (one),
    revision   text,
    text       text,
    failure    text,
    checked_at timestamptz NOT NULL DEFAULT now(),
    CHECK ((revision IS NULL) = (text IS NULL)),
    CHECK ((failure IS NULL) = (text IS NOT NULL))
);
