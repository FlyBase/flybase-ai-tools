# flybase-mcp

The FlyBase MCP server: a Rust crate (library plus the `flybase-mcp` binary) that serves FlyBase data over
MCP Streamable HTTP. Tools are listed with their schemas in [`docs/tools.md`](../docs/tools.md); running it
in production is covered in [`docs/deployment.md`](../docs/deployment.md).

## Toolchain

Stable Rust with `clippy` and `rustfmt` (`rust-toolchain.toml` pins the channel). If cargo is not on your
`PATH`:

    export PATH="$HOME/.cargo/bin:$PATH"

Run every command below from `mcp/`.

## Databases

The integration tests need a chado database with the `mcp` migrations applied. They read `CHADO_URL` and
default to a full release restore running locally in Docker on port 5498:

    postgres://flybase_mcp:flybase_mcp@127.0.0.1:5498/flybase

CI uses the small fixture database instead, on port 5499. See [`fixture/README.md`](../fixture/README.md)
for `export.sh` and `load.sh`. To test against the fixture locally, start it and override the default:

    fixture/load.sh                              # from the repo root
    CHADO_URL=postgres://flybase_mcp:flybase_mcp@127.0.0.1:5499/flybase cargo test --tests

The test server applies migrations only when the startup check fails. Set `FLYBASE_TEST_MIGRATE=1` to force
a rebuild after editing a migration; it takes about a minute and locks the derived tables.

## Tests

    cargo test --lib       # unit tests, no database
    cargo test --tests     # integration tests in tests/, need CHADO_URL
    cargo fmt && cargo clippy --all-targets -- -D warnings

Each file in `tests/` is its own binary and starts one in-process server on a random port, shared by its
tests (`tests/support/server.rs`). Use `support::server::call` for a successful call's structured content
and `call_raw` to assert on errors.

See [website parity checks](../docs/website-parity.md) for the reference results covered by each tool's tests.

## Layout

- `src/server.rs`: `FlyBaseServer`, `all_tool_routers`, the axum app (`/mcp`, `/health`, `/metrics`).
- `src/tools/`: one module per tool, each with its own `#[tool_router]`.
- `src/report/`: `get_report` section code, one `ReportType` per ID prefix.
- `src/backends/`: the connection pool (`chado.rs`) and the named-query registry (`sql.rs`).
- `src/backends/coordinates.rs`: the bundled release 5 to release 6 coordinate map.
- `src/backends/cache.rs`: the response cache, the RNA-seq matrix cache, and BLAST job tokens.
- `src/backends/blast.rs`: the client for the private BLAST job API.
- `src/backends/wiki.rs`: the read-only MediaWiki client for the FlyBase wiki and its text converters; the
  `search_wiki` and `get_wiki_page` tools are in `src/tools/wiki.rs`. Configured by `WIKI_BASE_URL`
  (`http://<wiki-private-ip>/`) and `WIKI_HOST_HEADER` (default `wiki.flybase.org`).
- `src/limits.rs`, `src/output.rs`, `src/error.rs`: permits, the result envelope, and error classes.
- `sql/queries/<tool>/*.sql`: one query per file, parameters bound as `$1`, `$2`, ...
- `sql/migrations/NNN_name.sql`: idempotent migrations run by `flybase-mcp migrate`.
- `src/bin/tool-catalog.rs`: prints `docs/tools.md`.

Data files: the coordinate map is described in `data/coordinates/README.md` (source, licence, and how it was
built); `scripts/build_coordinate_map.sh` at the repository root rebuilds it.

Scripts (repository root `scripts/`):

- `scripts/coordinate_parity.sh`: converts FlyBase's release 5 anchor insertion sites through a running
  server and compares them with FlyBase's release 6 anchor table.
- `scripts/load_test.sh`: the load test (results in `docs/load-test.md`).

## Handler pattern

Every tool handler has the same shape:

1. Compute `ResponseCache::key(T, &p)` and wrap the work in `self.caches.response.get_or_else(key, future)`.
   The key is the tool name plus the JSON of the typed parameters, so params structs (and the enums they
   contain) derive `Serialize` so they can be keyed. A hit returns without a permit or a connection; errors,
   and reports whose `section_errors` is non-empty, are returned but never cached; identical in-flight calls
   share one computation. The old steps 1 to 4 follow inside the future:
2. Take a permit with `self.limits.light(T)` (or `heavy`) so database work stays bounded globally. A permit
   that does not arrive within 5 s becomes a "busy" error.
3. Check out one connection with `self.chado.get(T)` and run every query for the call on it with
   `Chado::query_on(&conn, T, "tool/query_name", &[...])`. `self.chado.query` is a shortcut for a call
   that runs a single query. Never check out a second connection inside a call; under load the pool can
   deadlock against itself.
4. Build the result with `Envelope::new(T, &self.release)` and return `ToolResult<CallToolResult>`.
5. Exit through `output::complete(T, started, res)`, which records metrics and turns a `ToolError` into an
   MCP error result. The public method returns `Ok(complete(...))`; the work lives in an `*_impl` method.

BLAST and `convert_coordinates` skip the cache: BLAST results belong to a job token and the coordinate
converter is a pure in-process map. The two wiki tools are cached but take `self.limits.wiki(T)` instead of
a chado permit, so a slow wiki never holds database capacity. The cache is bounded by `FLYBASE_MCP_RESPONSE_CACHE_MB` (default 256,
0 disables it) with a 6 h TTL.

`src/tools/species.rs` is the smallest example.

### Heavy tools

Five tools can scan large annotation sets: `batch_download`, `map_features`, `entities_for_term`, `cytosearch`,
and `get_disease_models` when its input is a DOID term. They take `self.limits.heavy(T)` instead of the light
permit and run their queries inside `self.chado.heavy(T, async |tx| { ... Chado::query_tx(tx, ...) })`, which
sets the 45 s statement timeout for that read-only transaction only; everything else keeps the 10 s session
default. The `cvterm::MAX_DESCENDANTS` guard refuses a term whose descendant set would make the closure join
too wide. `src/tools/entities.rs` is the reference shape.

## Adding a tool

1. Create `src/tools/<tool>.rs` with a params struct (`Deserialize`, `JsonSchema`,
   `#[serde(deny_unknown_fields)]`, a doc comment on every field) and an
   `#[tool_router(router = tool_router_<tool>, vis = "pub")] impl FlyBaseServer` block. The description is
   one or two sentences plus a "Use when" line that separates it from neighbouring tools.
2. Add the module to `src/tools/mod.rs` and its router to `FlyBaseServer::all_tool_routers` in
   `src/server.rs`.
3. Put its SQL in `sql/queries/<tool>/<name>.sql` and register each file in `src/backends/sql.rs`
   (a unit test fails if a file is missing from the registry).
4. If a query reads a relation not yet in `sql/queries/startup/tables.sql`, add it there and bump
   `STARTUP_RELATIONS` in `src/backends/chado.rs`. A query that calls a database function adds it to
   `sql/queries/startup/functions.sql`, which the startup check verifies the role can execute.
5. Add `tests/tools_<tool>.rs` using `mod support;` and the shared server.
6. Regenerate `docs/tools.md` (below).

## Adding a report section

1. Write `sql/queries/report/<type>/<section>.sql` and register it in `src/backends/sql.rs`.
2. Add one `match` arm for the section name in that type's `section` method in `src/report/<type>.rs`.
   List sections query `ctx.fetch` rows (one more than the limit) and return `paged(rows, ctx.limit)`.
3. Add the name to the type's `DEFAULT` list if it is cheap and broadly useful, else to `OPTIONAL`.
   `list_options` and section validation read these lists. For a pageable section, also register it
   in `offset_sections()`, apply `ctx.offset` after a stable sort, and return `offset_page` so a
   client can resume from the last row delivered.
4. Cover it in `tests/tools_report_*.rs`.

Sections shared by many types (identity, location, props, references, synonyms, external links,
relationships, stocks, stock count) have helpers in `src/report/mod.rs` over `sql/queries/report/common/`;
call those rather than re-querying. Non-feature types (gene groups, disease models, cell lines, strains,
libraries, references) have their own `references` and `synonyms` queries because `report/common/*.sql` join
`feature`. A section that fails with anything but `NotFound` is returned as
`{"error", "message"}` and listed in `section_errors`, so the rest of the report still answers.

A new ID prefix needs a new `ReportType` module, an arm in `report::for_id`, and its label from
`report::PREFIX_LABELS` in the `get_report` description (a unit test checks the two agree).

## Regenerating the tool catalog

    cargo run --bin tool-catalog > ../docs/tools.md

CI runs the same command and fails if the committed `docs/tools.md` differs, so regenerate it whenever a
tool's name, description, or parameters change.

## Docker

    docker build -t flybase-mcp .

See [`docs/deployment.md`](../docs/deployment.md) for the environment, migrations, and nginx.

### Imaging Methods and ChEBI term reports

`get_term` and `get_report` support exact FBbi and ChEBI term IDs when the server has
the matching FlyBase release projection. Reports include definitions, synonyms, and direct parents and
children. ChEBI alternate IDs from the release resolve to their canonical IDs. Use
`search_vocabulary` for terms stored in Chado. Stock vocabulary reports give stock counts and link
to the FlyBase stock lists. For the other Chado vocabularies, `entities_for_term` lists annotated entities.

Export the projection from a completed FlyBase website release tree. The exporter reads the
site's GOBO indexes and release ontology downloads using Perl's `DB_File` and
`IO::Uncompress::Gunzip` modules.

```sh
perl scripts/export_release_terms.pl /path/to/flybase-server FB2026_03 > release-terms.json
```

After the exporter succeeds, mount the JSON file read-only in your container, or copy it into your
deployment image. Set `FLYBASE_MCP_RELEASE_TERMS_PATH` to the file's path in the container. The
server loads it at startup and rejects incomplete projections or a release that differs from
`FLYBASE_RELEASE`. With the path unset, FBbi and ChEBI term lookups return `backend_unavailable`.
Regenerate the file from the same website release each time you update `FLYBASE_RELEASE`.

### Image reports

Use `get_report` with an exact FBim ID, such as `FBim0000001`. The image report includes species and
record dates, the caption and full-size and thumbnail links, anatomy and other ontology annotations,
and public source references. Use the optional `regions` section for anatomy polygons in original
image pixels. The `annotations`, `regions`, and `references` sections support `next_offset` when
requested individually.

Export the data from a completed FlyBase website release tree with Python 3.10 or later. The
exporter reads the image report XML and checks it against the rendered report and image archives.

```sh
python3 scripts/export_release_images.py /path/to/flybase-server FB2026_03 > release-images.json
```

After the exporter succeeds, mount the file read-only and point `FLYBASE_MCP_RELEASE_IMAGES_PATH`
at it. The server requires the projection to match `FLYBASE_RELEASE` and returns
`backend_unavailable` for image reports when the path is unset. Regenerate the file for each release.

### QueryBuilder templates

Use `query_records` with `{"templates":{"action":"list"}}` to browse gene templates.
The response includes website target codes and all keywords for the current target.
For example, `{"templates":{"action":"list","target":"fbal","keywords":["GAL4"]}}`
returns allele templates tagged with GAL4. Multiple keywords must all match.
Use `{"templates":{"action":"get","id":"1.template"}}` for the original QueryBuilder
text, including the example query clauses. These calls browse and retrieve templates.
Use the website QueryBuilder to open the original syntax.

Regenerate the bundled release catalog with
`python3 scripts/build_query_templates.py --query-ui /path/to/query-ui --output mcp/data/query_templates.json`.

### QueryBuilder field catalog

Pass `{"field_catalog":{"dataset":"fbal","text":"associated_gene"}}` to
`query_records` to look up a website field by ID or displayed name. Omit the
filters to page through every field in website dataset and menu order.
Each response includes the available datasets and their website defaults.
The `query_records_selectors` array lists the output record class, typed fields, operators and
dictionary availability in the installed query index. An empty array means
the field has no corresponding typed selector. A null value means the index
is unavailable. The website assigns upload field IDs per browser session.

Regenerate the bundled menu with
`python3 scripts/build_query_field_catalog.py --query-ui /path/to/query-ui --output mcp/data/query_field_catalog.json`.

### Saved QueryBuilder files

Within `query_records`, pass `{"saved_query":{"action":"open","query_text":"..."}}`
to reopen a website query as an ordered, editable `document`. Each segment retains
its join, source, field, label, value, and case flag. Edit or reorder its lines, then
pass `{"saved_query":{"action":"save","document": ...}}` for UTF-8 `query_text`
that can be imported into website QueryBuilder. The file uses LF line endings and
preserves comments, metadata and segment order. Use `{"saved_query":{"action":"new"}}`
for a fresh gene query, or supply a target code and species. Each document supports
up to 128 lines and 16 KiB. Segments that refer to an uploaded list depend on the
original website session. File operations return query definitions for later use.

To execute a supported saved query, use `{"saved_query":{"action":"run","query_text":"..."}}`.
The source, field prefix and output target must identify the same record class.
Supported clauses include primary IDs, alphanumeric current symbols, integer comparisons,
and a field's advertised `IS NULL` or `IS NOT NULL` condition. Up to eight clauses
can be combined using AND, OR and BUT NOT. A run returns the usual count and ordered IDs
and accepts `limit`, `offset` and `within_ids`. The file species defaults to Dmel,
including when you restrict to selected IDs. For example, the original text from
`29.template` finds D. melanogaster transcripts longer than 3,000 bases.
Queries with cross-class projections,
specialized editors or unsupported text expressions return a field or line error.

## Website RNA-seq profile searches

`rnaseq_profile_search` and `rnaseq_similar_genes` accept `mode="website"` to use the binned QuickSearch data for the four modENCODE series. Call either tool with `mode="website", list_options=true` to see the release's datasets, sample labels, and developmental sample groups. The default mode continues to use RPKM.

- A profile search accepts up to four ordered `legs`. Each leg selects a `dataset` and supplies up to 64 conditions. Set `first_sample` to the one-based sample number and optionally `last_sample` to the other end of an inclusive range. Use bins 1–8. `at_least` matches if any sample in the range reaches the bin. `at_most` requires every sample in the range to be at or below the bin. Each leg requires all its conditions. The website stops at the first empty leg and retains the preceding intersection. The MCP response names that leg in `stopped_at_empty_leg` and returns the matching IDs in FlyBase ID order.
- A similarity search accepts a FlyBase gene ID or exact website gene symbol, a `dataset`, and optional zero-based `sample_indices`. Omit the indices to compare every sample. Repeated indices and their order are preserved. The result includes the seed and each candidate's bins at the requested samples. Correlation is reported as a percentage. Exact ties sort by FlyBase ID. The website includes the seed in the ranking, treats constant profiles as zero correlation, and groups the first `nmax + 1` rows for paging. `nmax` defaults to 100.
- Both routes accept `limit` and `offset`, and return the exact total, number returned and `next_offset` for the selected result set. A page contains up to 100 rows.

For a local or hosted MCP server, build the optional offline index from the matching FlyBase website release and configure it with `FLYBASE_MCP_RNASEQ_PROFILES_PATH`. The builder uses Python, SQLite and Perl's `DB_File`. Supply a trusted checksum manifest for the release. Its `release` field names the FlyBase release and its `sha256` object maps paths relative to the website root to input checksums. Include the four `expr_gensearch_*2.cat` matrices and `id_resolver.bdbhash` and `sym_resolver.bdbhash`. The server checks the data release before loading the index.

```sh
python3 scripts/build_rnaseq_profiles.py \
  --flybase-root /path/to/flybase-server \
  --release FB2026_03 \
  --source-manifest /path/to/rnaseq-release-sources.json \
  --output /path/to/rnaseq-profiles-FB2026_03.sqlite
```
