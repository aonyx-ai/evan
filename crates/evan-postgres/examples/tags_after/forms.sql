-- PROTOTYPE for aonyx-ai/evan#101, never merged: the forms that need a
-- function. Each function returns the position of the first event of one
-- query item after a place, or NULL.

-- A step from tag to tag. The loop asks one tag for its next position at or
-- after the candidate. If the tag gives a later position, this position is
-- the new candidate. If each tag gives the candidate, the candidate is the
-- answer. The primary key has the kind before the position, so one lookup of
-- a tag is one probe for each kind.
CREATE FUNCTION evan_step(kinds text[], tags text[], place bigint) RETURNS bigint
LANGUAGE plpgsql STABLE AS $$
DECLARE c bigint := place + 1; n bigint; agreed int := 0; i int := 0; m int := cardinality(tags);
BEGIN
    LOOP
        SELECT min(y.p) INTO n FROM unnest(kinds) AS k(kind), LATERAL (
            SELECT x.position AS p FROM evan_event_tags x
            WHERE x.tag = tags[i % m + 1] AND x.kind = k.kind AND x.position >= c
            ORDER BY x.position LIMIT 1) y;
        IF n IS NULL THEN RETURN NULL; END IF;
        IF n = c THEN agreed := agreed + 1; ELSE c := n; agreed := 1; END IF;
        IF agreed >= m THEN RETURN c; END IF;
        i := i + 1;
    END LOOP;
END $$;

-- A merge of the rows of the tags. For each tag, one walk reads its rows
-- after the place over all kinds in the order of the positions. A merge join
-- of these walks stops at the first common position. The settings of the
-- function leave the planner only this plan. The walk of each kind needs its
-- own `ORDER BY`. Without it, PostgreSQL sorts each row of the tag, also with
-- these settings.
CREATE FUNCTION evan_merge(kinds text[], tags text[], place bigint) RETURNS bigint
LANGUAGE plpgsql STABLE
SET enable_nestloop = off SET enable_hashjoin = off SET enable_sort = off
SET enable_bitmapscan = off SET enable_seqscan = off AS $$
DECLARE q text; found bigint;
BEGIN
    SELECT 'SELECT s1.position FROM ' || string_agg(
        format('(%s) s%s', (SELECT string_agg(format('(SELECT t.position FROM evan_event_tags t WHERE t.tag = ($2)[%s] AND t.kind = ($1)[%s] AND t.position > $3 ORDER BY t.position)', i, j), ' UNION ALL ') FROM generate_series(1, cardinality(kinds)) AS j), i)
        || CASE WHEN i > 1 THEN format(' ON s%s.position = s1.position', i) ELSE '' END, ' JOIN ' ORDER BY i)
        || ' ORDER BY s1.position LIMIT 1'
    INTO q FROM generate_series(1, cardinality(tags)) AS i;
    EXECUTE q INTO found USING kinds, tags, place;
    RETURN found;
END $$;

-- A merge of the rows of the tags for each kind apart. For each kind, a merge
-- join reads the rows of each tag after the place in the order of the
-- positions, and it stops at the first common position. The best position so
-- far is the upper limit for the next kind. With `first_only`, the function
-- returns at the first kind that has a common position, which is enough for
-- the check of an append.
CREATE FUNCTION evan_merge_kind(kinds text[], tags text[], place bigint, first_only boolean) RETURNS bigint
LANGUAGE plpgsql STABLE
SET enable_nestloop = off SET enable_hashjoin = off SET enable_sort = off
SET enable_bitmapscan = off SET enable_seqscan = off AS $$
DECLARE joins text; q text; best bigint := 9223372036854775807; n bigint; k text; hit boolean := false;
BEGIN
    SELECT coalesce(string_agg(format(' JOIN evan_event_tags t%1$s ON t%1$s.tag = ($2)[%1$s] AND t%1$s.kind = $1 AND t%1$s.position = t1.position AND t%1$s.position > $3 AND t%1$s.position < $4', i), ''), '')
    INTO joins FROM generate_series(2, cardinality(tags)) AS i;
    q := 'SELECT t1.position FROM evan_event_tags t1' || joins
        || ' WHERE t1.tag = ($2)[1] AND t1.kind = $1 AND t1.position > $3 AND t1.position < $4 ORDER BY t1.position LIMIT 1';
    FOREACH k IN ARRAY kinds LOOP
        EXECUTE q INTO n USING k, tags, place, best;
        IF n IS NOT NULL THEN
            best := n; hit := true;
            IF first_only THEN RETURN best; END IF;
        END IF;
    END LOOP;
    IF hit THEN RETURN best; END IF;
    RETURN NULL;
END $$;

-- A walk in the order of the positions. A count of at most 1,000 rows of each
-- tag selects the tag with the fewest rows. One walk reads the rows of this
-- tag over all kinds in the order of the positions, and `tags @> ...` on the
-- row of each event examines the other tags. The settings of the function
-- leave the planner no sort, so the walk stops at the first event of the item.
CREATE FUNCTION evan_walk(kinds text[], tags text[], place bigint) RETURNS bigint
LANGUAGE plpgsql STABLE
SET enable_sort = off SET enable_bitmapscan = off SET enable_seqscan = off AS $$
DECLARE rare text; walks text; found bigint;
BEGIN
    SELECT c.tag INTO rare FROM unnest(tags) AS c(tag)
    ORDER BY (SELECT count(*) FROM (SELECT 1 FROM evan_event_tags p WHERE p.tag >= c.tag AND p.tag <= c.tag ORDER BY p.tag, p.kind, p.position LIMIT 1000) n), c.tag LIMIT 1;
    SELECT string_agg(format('(SELECT t.position FROM evan_event_tags t WHERE t.tag = $1 AND t.kind = ($2)[%s] AND t.position > $3 ORDER BY t.position)', i), ' UNION ALL ')
    INTO walks FROM generate_series(1, cardinality(kinds)) AS i;
    EXECUTE 'SELECT u.position FROM (SELECT x.position FROM (' || walks || ') x ORDER BY x.position OFFSET 0) u'
        || ' WHERE (SELECT e.tags @> $4 FROM evan_events e WHERE e.position = u.position) ORDER BY u.position LIMIT 1'
    INTO found USING rare, kinds, place, tags;
    RETURN found;
END $$;
