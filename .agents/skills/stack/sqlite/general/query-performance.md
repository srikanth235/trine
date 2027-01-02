# SQLite query plans

Use the bundled engine, representative data and realistic bound parameters. Start from the result contract, including ties, missing values and sort direction. Bind data values. For variable SQL structure, select from a small set of trusted expressions.

## Prove the work is bounded

1. Read [EXPLAIN QUERY PLAN](https://www.sqlite.org/eqp.html) for each loop, including subqueries. `SCAN` can traverse a whole index. `SEARCH` can still match most rows. Covering avoids table lookups. A temporary B-tree signals extra sorting or grouping work. Plan text can change between engine versions.
2. Match [index prefixes](https://www.sqlite.org/optoverview.html) to equality predicates, then ranges and ordering. Check collation and direction. Gaps and inequalities usually end the usable search prefix. A statistics-dependent skip-scan needs evidence. Weigh read savings against write and storage cost.
3. Page by the full stable ordering key with a unique tie-breaker. Define how NULLs sort and advance. A `LIMIT` bounds output only. Check the first, middle, deep and final pages, including many equal sort keys and no matches.
4. Compare rows, statements and VM steps as unrelated data grows. For [change history](../../../../../crates/engine/src/store.rs), check both the global and per-app query. Interleave many changes for other apps and verify the exclusive `before` cursor in descending ID order. Walk all pages to detect gaps or duplication.

## Prefix search

For the built-in [LIKE optimization](https://www.sqlite.org/optoverview.html#the_like_optimization) on text, bind the complete pattern to a statement prepared with `sqlite3_prepare_v2` or its modern equivalent. A literal prefix can drive a range search. A leading wildcard or SQL concatenation such as `?1 || '%'` defeats that optimization.

- Default ASCII-insensitive `LIKE` needs a `NOCASE` index for this optimization. Case-sensitive `LIKE` and `GLOB` need `BINARY`. Avoid the [deprecated case_sensitive_like pragma](https://www.sqlite.org/pragma.html#pragma_case_sensitive_like).
- Escape user wildcard characters when the intent is a literal prefix. An ASCII escape such as `LIKE ?1 ESCAPE '!'` is compatible with the optimization. Also escape the escape character.
- Check the actual plan. Custom implementations can disable the optimization. Built-in case folding is limited to ASCII. Preserve the product’s search semantics.

[Sources, changes and licenses](../../SOURCES.md#sqlite)
