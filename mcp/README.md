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

### Cytological mapping sources

Use `cytosearch` with `mapping_source="cytology"` for band-based mapping,
`"sequence"` for the sequence-mapped CytoSearch catalog, or `"both"` to compare
them in one response. For example, query `location="91A1"` and
`mapping_classes=["gene", "insertion", "inversion_breakpoint"]`. Send the same
selectors and the returned `next_offset` for the next page.

Band queries use the Chado chromosome-band projection by default. Add
`band_source="website"` to use the CytoSearch website's estimated window for a
polytene band, subdivision, division, or forward range on one arm. The
response identifies the projection as `band_source`. For example, with
`location="21A"`, the website window is `2L:7525..22221` in FB2026_03.
Set `include_partial=false` to keep rows within or containing the window.
Supply an explicit genomic interval when you already know the desired
bounds.

Rows come from the six arm catalogs used by the FlyBase website. Their
cytological labels and location strings preserve the catalog's text. A
cytology-mapped row's start and end are estimated from its cytology; the
underlying mapping can be based on microscopy, relative molecular mapping, or
other curated evidence. The `mapping_evidence` list gives available Chado
properties and references explicitly attached to each property. An unordered
native location keeps its text with null numeric boundaries and overlap. The
catalog covers 2L, 2R, 3L, 3R, 4 and X.

To enable these selectors, mount the matching website release's
`cytosearch/regions` directory read-only and set `FLYBASE_MCP_CYTO_CATALOG_DIR`.
It must contain the native `cytosearch-regions.json` manifest and its six TSV
files. To enable the website band projection, include `query-gbrowse.json`
and `genome-cyto-seq.txt` from the same release's website query/gbrowse
artifact. The service checks the release, sizes, and SHA-256 digests at
startup.

### Imaging Methods and ChEBI term reports

`get_term` and `get_report` support exact FBbi and ChEBI term IDs when the server has
the matching FlyBase release projection. Reports include definitions, synonyms, and direct parents and
children. ChEBI alternate IDs from the release resolve to their canonical IDs. Use
`search_vocabulary` to search names and synonyms across the configured vocabularies, or select
`vocabularies=["fbbi"]` for imaging methods or `["chebi"]` for the release slice of ChEBI. Stock vocabulary reports give Chado stock counts. The optional published annotation
index also lists stock report IDs. Use `entities_for_term` for descendant membership.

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
Chemical reports accept the pageable `chemical_roles` section. The exporter includes the chemical-to-role
associations displayed by the FlyBase website. Regenerate older projections to enable this section,
and regenerate from the same website release each time you update `FLYBASE_RELEASE`.

The same projection provides `get_term` with `sections.ontology_history` when
the term occurs in the ten released source ontologies. It includes the OBO
source link, `alternate_ids`, `is_obsolete`, `replaced_by`, and `consider`.
The two guidance lists preserve different source tags. An exact primary
stanza takes precedence, including an obsolete primary ID also listed as an
alternate by a current term. A uniquely owned alternate ID resolves to its
primary ID. ChEBI coverage follows the FlyBase role slice. Regenerate the projection
to populate `sections.external_references` with OBO cross-references, definition and
synonym citations, and term viewers. The section links to the release OBO. Citations
carry their original identifier and include a URL where FlyBase has a supported link.
Viewer links are based on the FlyBase term report.

### Exact term annotations

Set `annotation_view=direct_fields` to get named fields and counts of distinct
records from the published catalog. Set `annotation_view=statements` to see exact-term
and qualified statement groups. Compound headings preserve the original order of
terms and qualifiers. A bare term heading is the catalog's positive membership
group. Each result contains counts by FlyBase record class. Use the returned
`annotation_key` and one of its `record_counts` class codes in
`annotation_view=records` to page through the matching report IDs. Follow
`next_offset` for all three views. Each view covers the requested term itself.
The catalog records statement-to-report associations. Follow report links for individual
phenotype, interaction, or disease evidence and publication details. Use
`annotation_view=go_evidence` for exact GO annotation rows from Chado, including their
publication, curation properties, cross-references and NOT polarity. Filter by
`gene_id`, `go_qualifier`, or `negated` before paging. Each row has the evidence for
that annotation.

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

### Expression tools

`find_expression_tools` reads the release expression-pattern index, the FlyMart expression table, the general relationship catalog and the split-system combinations file. It returns associated alleles, observations with their original owner and citations, or curated combinations with their matching components. FlyBase’s indexed terms include ancestor terms. All supplied criteria must match one pattern.

Build the SQLite index with Python 3.11 or newer. Supply the website release’s expression-tools SQLite projection, vocabulary maps and relationship offsets, their matching general catalog, the compressed FlyMart SQL dump and the compressed split-system combinations TSV. The input manifest contains `release` and a `sha256` object keyed by the six input argument names.

```sh
python3 scripts/build_expression_tools.py --release FB2026_03 --manifest sources.json \
  --native expression-tools.sqlite --maps maps.sqlite --offsets relationship-index.sqlite \
  --catalog crossrefs.cat --flymart FB2026_03.sql.fixed.gz \
  --combinations split_system_combinations_fb_2026_03.tsv.gz --output expression.sqlite
```

Set `FLYBASE_MCP_EXPRESSION_TOOLS_PATH` to the sealed output for the configured release. The build checks that every owner and set of queryable coordinates is present in both the native pattern index and the cited observations. A mismatch stops the build before the output is replaced.
