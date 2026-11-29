# Examples

These are questions a biologist might type to an assistant connected to the FlyBase MCP server
(`https://mcp.flybase.org/mcp`). Each one shows the tool call the assistant makes and what comes back.
The examples use FlyBase release FB2026_03. IDs and counts can change between releases.

You never have to write these calls yourself. Ask the question in plain language and the assistant picks the
tool. The calls are here so you can see what the server can answer, and so client developers can test it.
Every tool's arguments are listed in [tools.md](tools.md).

Most tools need a FlyBase ID. When you give a symbol or a name, the assistant usually calls `resolve` first and
then passes the ID on. Those extra `resolve` steps are left out below.

## Find expression drivers

“Which expression-driver alleles are associated with elav?”

```json
{"name":"quick_search","arguments":{"mode":"expression_driver","query":"elav"}}
```

FlyBase FB2026_03 returns 12 allele IDs. To look for a driver with an expression pattern, supply `criteria` instead of a gene query. For example, `{"anatomy":"wing disc","anatomy_qualifier":"dorsal"}` finds 15 alleles. The results can be paged and passed to `batch_download` for their symbols.

## Search expression annotations and phenotypes

“Which genes have curated expression in the mushroom body during the third instar larval stage?”

```json
{"name":"quick_search","arguments":{"mode":"curated_expression","criteria":{"stage":"third instar larval stage","anatomy":"mushroom body"},"limit":20}}
```

The FB2026_03 result contains 29 gene IDs. Use the returned `next_offset` for the rest. Pass the IDs to `batch_download` for symbols or other fields. Each form value accepts up to 256 bytes. Use a literal term name or its ontology ID. If a name contains regex punctuation (`.`, `*`, `[`, `^`, `$`, `\`, `{`, `}`), use the ID when available. The form also rejects control characters, percent-encoded ASCII and numeric field prefixes.

“Which D. melanogaster alleles have both a lethal phenotype and an affected fat body?”

```json
{"name":"quick_search","arguments":{"mode":"phenotype","criteria":{"phenotype_class":"lethal","affected_anatomy":"fat body"},"limit":10}}
```

This query returns 324 allele IDs in FB2026_03. Each group of refinements narrows the corresponding annotation. A record must satisfy both groups when both are supplied.

## Identify genes, alleles, and other entities

`resolve`, `search`, `quick_search`, `quick_search_suggestions`, `validate_ids`, `list_species`

### "What is the FlyBase ID for wingless?"

```json
{"name": "resolve", "arguments": {"query": "wingless"}}
```

Returns ranked matches. The first is gene FBgn0284084, symbol `wg`, matched on its full name.

### "Which fly genes are called insulin-like peptides?"

```json
{"name": "search", "arguments": {"query": "insulin-like peptide", "data_class": "gene", "species": "Dmel", "limit": 10}}
```

Returns hits for Ilp1 to Ilp7, starting with Ilp2 (FBgn0036046). A gene can appear more than once when
several of its synonyms match.

### "Find 2020 papers about Notch signaling."

```json
{"name": "search", "arguments": {"query": "Notch signaling", "data_class": "reference", "year": 2020, "limit": 3}}
```

Returns reference hits with titles and citations, starting with FBrf0244472 (Zhao et al., 2020, Biol. Open),
and `has_more` set for the next page.

### "Which stock is Bloomington 5905?"

```json
{"name": "search", "arguments": {"query": "5905", "data_class": "stock"}}
```

Returns FBst0005905 as the exact match, followed by prefix matches such as 59050.

### "Run the website's Everything search for insulin-like peptide and show only fruit fly genes."

```json
{"name":"quick_search","arguments":{"mode":"everything","query":"insulin-like peptide","result_classes":["FBgn"],"species_categories":["dmel"],"limit":5}}
```

Returns 341 matching genes after both filters, out of 787 records in the original search. The
`class_counts` reflect the species filter and the `species_counts` reflect the class filter. Use
`id_symbol_name` to search the website's ID, Symbol, Name fields. Set `record_class` to apply the
website Data Class selector before counting results. The FBtp selector also includes molecular
constructs and molecular segments. `result_classes` filters the hit list after the search.

Omit `species_categories` for the website's default groups. Pass an empty list for all species or
choose named categories such as `dmel`, `hsap`, and `other_dros`. Results are in QuickSearch order.
Keep the same query and filters and send each `next_offset` as `offset` until it is null. The page
limit is 100 and the search limit is 50,000 matching records. Narrow the query or set a search-time
data class if the result exceeds this limit. Pass the returned IDs to `batch_download` for export.

### "Find Nusslein-Volhard's 1980 paper in Nature about segment number and polarity."

```json
{"name":"quick_search","arguments":{"mode":"references","author":"Nusslein-Volhard","year":"1980","abstract":"segment number and polarity","journal":"Nature","type":"paper"}}
```

Returns `FBrf0035438`. Use `reference_id` for FBrf IDs, PMID, PMCID or DOI. In references mode,
`query` searches any report field and `abstract` searches title and abstract. You can combine fields
and use the website's author Boolean operators and year ranges, bounds or exclusions.

### "Find the FlyBase human disease models matched by retinitis pigmentosa."

```json
{"name":"quick_search","arguments":{"mode":"disease","query":"retinitis pigmentosa","result_classes":["FBhh"]}}
```

Returns 12 `FBhh` model records. Without the class filter, the website disease result also includes
disease ontology terms, genes and alleles, for 372 records total. The search accepts disease names
or DOIDs and can match associated fly and human gene names, symbols or identifiers. Use a disease
model or gene ID with `get_disease_models` to read its relationships and evidence.

### "Find the QuickSearch pathway entry for wg."

```json
{"name":"quick_search","arguments":{"mode":"pathway","query":"wg"}}
```

Returns `FBgg0000889`. Use `gene_group`, `pathway`, or `complex` to match the corresponding website
tab. The same term can return different results on these tabs. For example, searching
`proteasome` with `complex` returns 11 complex records.

### "Find Gene Ontology biological-process terms for Notch signaling."

```json
{"name":"quick_search","arguments":{"mode":"go","query":"Notch signaling pathway","go_aspect":"biological_process"}}
```

Returns 16 terms in QuickSearch order, beginning with `GO:0007219`. Use `go_aspect` to choose
molecular function, biological process, or cellular component. Omitting it searches all GO
branches. Search using names, synonyms, GO accessions or wildcard text. Open a returned term
with `get_term` or use `entities_for_term` to list its FlyBase annotations.

### "Which fly genes encode proteins with InterPro domain IPR000539?"

```json
{"name":"quick_search","arguments":{"mode":"protein_domain","query":"IPR000539"}}
```

Returns five D. melanogaster genes beginning with `FBgn0001085` and `FBgn0003444`. Protein
domain search accepts InterPro accessions and signature text as well as UniProt family names.

### "What gene symbols does FlyBase QuickSearch suggest for smo?"

```json
{"name":"quick_search_suggestions","arguments":{"scope":"gene_symbol","query":"smo"}}
```

Returns up to 22 suggestions in website order, starting with `smo`, `smog` and `smoq`.
Choose the scope that matches the search field. The release dictionaries also suggest protein
domain signatures, GO terms by aspect, reference authors, journals and publication types.
Send a chosen value to `quick_search` to retrieve matching records.

### "Are these IDs still current: FBgn0000490, FBgn0004644, FBgn0000001, FBgn9999999?"

```json
{"name": "validate_ids", "arguments": {"ids": ["FBgn0000490", "FBgn0004644", "FBgn0000001", "FBgn9999999"]}}
```

Returns one status per input: 3 current (`dpp`, `hh`, `snRNA:4.5S`) and 1 unknown (FBgn9999999).

`validate_ids` accepts up to 50,000 inputs within the 1 MiB request limit. For lists over 500, keep the
same inputs and filters and pass the returned `next_offset` as `offset` until it is `null`. The default
page size is 1,000. Set `limit` to request smaller pages, including for lists of 500 or fewer inputs.
The response keeps input order and duplicates, and `counts` summarizes the rows in the current page.
If a page reaches the response size limit, `next_offset` points to the first input still to return.
If a page has too many candidate matches, retry the same `offset` with a smaller `limit`. If one input
exceeds the match or response limit by itself, the error gives its offset and the offset for resuming
with any later inputs. An invalid input too long to echo in one response still gets a row with a short
display prefix, `input_truncated: true`, and its original `input_bytes`.

### "What does the website ID Validator return for wg, CG10480, and Q9V3A6?"

```json
{"name": "validate_ids", "arguments": {"mode": "website", "ids": ["wg", "CG10480", "Q9V3A6", "wg"]}}
```

The website identifies `wg` as the gene `FBgn0284084` and the transgenic construct
`FBtp0001652`. It maps `CG10480` to `FBgn0002638` and `Q9V3A6` to `FBgn0261274`.
Both occurrences of `wg` have the same matches in website order. Each match includes the
website’s class label, symbol and report link when available, plus its update and repeated-mapping
flags. The result status is `matched`, `updated`, `ambiguous`, `unknown` or `not_displayed`.
`not_displayed` means the website omitted the input with non-melanogaster matches disabled.

Website mode accepts up to 1,000 individual ID or symbol tokens per request. The website’s synonyms and
secondary IDs checkbox is enabled by default. Set `include_synonyms` to `false` to clear it.
The website’s fallback lookups still apply. Set `include_non_dmel` to `true` to return
non-melanogaster matches and enable the website’s alias lookup. Use `limit` to choose a page
size from 1 to 1,000, with a default of 100. Response size may reduce the page size. Resend the
same list and options with `report_id` and each `next_offset` within two minutes. `unique_validated_count` and
`unknown_count` describe the full website report and count unique IDs and inputs respectively.
The submitted tokens go to the FlyBase website.

### "Which Drosophila genomes does FlyBase have?"

```json
{"name": "list_species", "arguments": {}}
```

Returns organisms with assemblies in the FlyBase release, their abbreviations (Dmel, Dsim, Dpse, ...),
and the Muller element synteny table.

### "List FlyBase organism abbreviations, including organisms without genome assemblies."

```json
{"name": "list_species", "arguments": {"include_unsequenced": true, "limit": 100}}
```

`organisms_total` counts all organisms with abbreviations and `assemblies_total` counts those with
assemblies. Use `count_shown` for the number on the current page. When `has_more` is true, repeat the
call with the same filter and limit and pass `next_offset` as `offset`.

## Reports, batch downloads, and sequences

`get_report`, `batch_download`, `get_sequence`

### "Give me a summary of wingless."

```json
{"name": "get_report", "arguments": {"id": "FBgn0284084"}}
```

Returns the default gene sections: CG4889, cytology 27F1, location 2L:7307159..7316265 (+), a GO summary,
118 orthologs, a phenotype summary, and 807 stocks.

### "List the first five Ubx transcripts and its synonyms."

```json
{"name": "get_report", "arguments": {"id": "FBgn0003944", "sections": ["transcripts", "synonyms"], "limit_per_section": 5}}
```

Returns Ubx-RA (FBtr0083347, 4,282 nt) to Ubx-RE with their polypeptides, `has_more: true`, and the gene's
synonyms. Pass `list_options: true` to see every section a type offers.

### "List all Notch allele associations."

```json
{"name": "get_report", "arguments": {"id": "FBgn0004647", "sections": ["alleles"], "limit_per_section": 100}}
```

Read `sections.alleles.items`. When `sections.alleles.next_offset` is a number, pass it as
`offset` with the same ID and section to get the next page. Stop when it is `null`.
One allele ID can appear more than once when it has distinct gene associations. The
`is_alleleof` and `gene_is_regulatory_region` fields identify direct allele relationships
and constructs containing the gene's regulatory region.

Use `list_options: true` to discover `pageable_sections` for any report type.
Experimental-tool reports support the same workflow for `constructs` and `insertions`.

### "Where has Notch expression been observed, and which papers report it?"

```json
{"name": "get_report", "arguments": {"id": "FBgn0004647", "sections": ["expression"], "limit_per_section": 25}}
```

Read `sections.expression.items` in report order. Each row identifies its category
(`transcript`, `polypeptide`, or `reporter`) and carries its own `references` with
FlyBase publication IDs and citation labels. Observation rows include stage and anatomy
with the assay for transcript and polypeptide expression or a `reporters` list for reporter expression. Descriptions, markers, and subcellular localization appear as separate
row kinds. Text fields preserve qualifiers and include the linked record or term IDs
where supplied. Pass `next_offset` as `offset` with the same ID and section until it is null.
For gene-level RNA-seq measurements use Batch Download's `gene_rpkm_report` precomputed file.

### "What kind of allele is w[1118]?"

```json
{"name": "get_report", "arguments": {"id": "FBal0018186"}}
```

Returns the allele summary: gene `w` (FBgn0003996), loss of function allele, spontaneous, 57 papers, a
phenotype summary led by abnormal eye color, and its stock count.

### "What is the genotype of Bloomington stock 5905?"

```json
{"name": "get_report", "arguments": {"id": "FBst0005905"}}
```

Returns the stock's identity and components: genotype `w[1118]`, a living stock at the Bloomington Drosophila
Stock Center, with component allele FBal0018186.

### "Give me symbol, name, location, cytology and CG number for dpp, hh, wg and Ubx as a table."

```json
{"name": "batch_download", "arguments": {"ids": ["FBgn0000490", "FBgn0004644", "FBgn0284084", "FBgn0003944"], "fields": ["symbol", "name", "location", "cytology", "annotation_id"], "format": "tsv"}}
```

Returns a 4-row TSV block, for example `hh  hedgehog  3R:23128169..23141906(-)  94E1-94E1  CG4637`. Call it
with `"list_options": true` to see the field catalog by class.

For lists of 501 to 50,000 IDs, the response includes `total`, `offset`, and `next_offset`.
Send the same IDs, fields, and format on each call, setting `offset` to the previous
`next_offset`. Stop when it is null. Pages contain up to 1,000 input rows and can be
shorter when the selected fields fill the response. To assemble a single TSV file,
keep the header from the first page and append the data lines from every page.
Pass `limit` (1 to 1,000) to request smaller pages or enable paging for a short list.

### "Give me the website Batch Download title and authors for these references."

```json
{"name":"batch_download","arguments":{"mode":"website_fields","record_class":"FBrf","ids":["FBrf0066905","FBrf0262355"],"fields":["TITLE","AUTHORS"],"format":"tsv"}}
```

For FBrf0066905 this returns *The Genome of Drosophila melanogaster.* and the authors D.L. Lindsley and G.G. Zimm. The `<newline>` marker separates authors in the website File export. Select a class with `list_options=true`, then pass its `record_class` with `list_options=true` for its column names and labels.

Each request takes exact FlyBase IDs from one website picker. The construct picker (`record_class="FBtp"`) accepts FBtp, FBmc and FBms IDs together. Its options list the accepted prefixes. Use JSON for named values and a resolution status per row. A resolved report with an empty field has a null value. An unresolved input also has a null report ID. TSV preserves website cell text and the requested column order, including dashes for empty website cells and blank columns for unresolved inputs.

For another page, resend the same arguments with the returned `next_offset`. Pages contain up to 100 inputs and can be shorter for wide fields. For a single large cell, request one ID and one field in JSON with `value_offset=0`. Append each `value_fragment` and pass `next_value_offset` until it is null. The offsets count UTF-8 bytes.

### "Which FlyBase records cross-reference these stock, literature, and allele records?"

```json
{"name": "batch_download", "arguments": {"mode": "record_cross_references", "ids": ["FBst0000002", "FBrf0015431", "FBal0012694"], "format": "json"}}
```

The response groups IDs by target record prefix. On FB2026_03, the stock links to
`FBal0000021`, `FBal0005583` and `FBba0000025`, the reference links to
`FBgn0000055`, and the allele links to `FBgn0004647`. Each row retains its input.
Exact symbols, mixed record classes and duplicate inputs are supported. Unknown inputs
have `status: "unknown"` and a null `id`. A resolved input can have no links.
Use `list_options: true` in this mode to see available target classes, or
set `target_classes` to restrict the export, for example `["FBgn", "FBal"]`.
Engineered plasmid and molecular segment IDs are grouped under `FBtp`.

Keep the same IDs, filters and format for each page. Pass `next_offset` as `offset`
and, when non-null, `next_link_offset` as `link_offset`. Omit `link_offset` whenever
`next_link_offset` is null. A record with more than
4,000 matching links spans pages, so its input offset can repeat. Links are ordered
by target class, then by ID. Stop when `next_offset` is null. TSV includes a header
for each page with the target classes present on that page. Use those headers to
align the columns when combining pages into one table.

### "Filter the FlyBase annotation ID file for Adh and dpp."

```json
{"name": "batch_download", "arguments": {"mode": "precomputed_files", "files": ["fbgn_annotation_ID"], "ids": ["Adh", "FBgn0000490"], "format": "tsv"}}
```

Call the same mode with `list_options: true` to see the release's available file
keys, relevant record classes, and full download URLs. Use the keys in `files`
in the order you want the files returned. Supply up to 50,000 IDs or identifiers.
When `identifier_lookup_available` is true, the filter accepts exact symbols,
synonyms, and supported external identifiers such as GenBank accessions,
PubMed IDs, and PMCIDs. Canonical FlyBase IDs from the catalog classes,
such as `FBgn0000055`, are matched as submitted, including secondary IDs.
The filter matches complete IDs in source rows. `unresolved_count` counts
inputs that the resolver could not translate into FlyBase IDs.

The response preserves source lines in file order, including lines that begin
with `#`. A source line that matches more than one submitted ID appears once.
A valid ID with no matches can return just the file's comments. JSON gives
`rows` with a `file` key and the original `line`, including its line ending
when present. TSV concatenates the same lines into `tsv`.

For more results, use `next_offset` as `offset` and keep the IDs, file order, and
format fixed. Stop when `next_offset` is null. Concatenate the TSV pages
directly, including any comments on later pages. Use JSON or request files
individually when files have different column layouts.

### "Get me the Wingless protein sequence."

```json
{"name": "get_sequence", "arguments": {"id": "FBgn0284084", "kind": "protein"}}
```

Returns one FASTA record per isoform. Here there is one: wg-RA, 468 residues, starting `MDISYIFVICLMALCSGG`.

### "I need 2 kb upstream of hedgehog for a reporter construct."

```json
{"name": "get_sequence", "arguments": {"id": "FBgn0004644", "kind": "upstream", "padding": 2000}}
```

Returns 2,000 bp from 3R:23141907..23143906 on the minus strand, the gene's own orientation.

### "What is the sequence of 2L:7307159-7307300?"

```json
{"name": "get_sequence", "arguments": {"region": {"chromosome": "2L", "start": 7307159, "end": 7307300}}}
```

Returns 142 bp of FASTA, starting `TCAGTTAAGCGTTGGCACTG`.

### "Download the Dmel FASTA records for these transcripts."

```json
{"name": "get_sequence", "arguments": {"ids": ["FBtr0070507", "FBtr0070490"]}}
```

The `fasta` field contains the release records sorted by ID. Repeated IDs appear once.
Use up to 50 IDs from one class (`FBgn`, `FBtr`, or `FBpp`). A valid ID without a Dmel
record appears as a `>ID not found` line at the end. `record_count` and `missing_count`
count the FASTA records and missing entries, respectively.

### "Download two Dmel regions on the minus strand with 10 bases of padding."

```json
{"name": "get_sequence", "arguments": {"strand": -1, "padding": 10, "regions": [{"chromosome": "2R", "start": 200, "end": 240}, {"chromosome": "2L", "start": 100, "end": 150}]}}
```

The `fasta` field contains `2R:190-250(-)` followed by `2L:90-160(-)`.
Bulk region responses keep input order, including repeated regions and missing
entries. Coordinates are 1-based and inclusive. Padding applies to both ends.
When a region crosses a chromosome boundary, the available sequence is returned.
An out-of-range start or unknown chromosome yields a missing entry. Use up to 50
regions, each up to 500 kb after padding. If the combined FASTA exceeds the response
limit, the tool returns `limit_exceeded` so you can submit smaller batches.

### Save the native FASTA for selected records

Use `get_sequence` with `source="sequence_downloader"` for the published
Sequence Downloader accessions, descriptions, and residues. This example
exports two clones from a selected HitList.

```json
{"name": "get_sequence", "arguments": {"source": "sequence_downloader", "ids": ["FBcl0741407", "FBcl0383108"]}}
```

Save `fasta` as a `.fasta` file. `records` identifies accessions for each input
in submission order, including repeats.
The values `record_absent` and `sequence_unavailable` distinguish an ID absent
from the release HitList index from a present report with no published sequence.
Submit up to eight IDs of one class. For large FASTA results, request fewer IDs.

## The genome: features, cytology, and coordinates

`map_features`, `cytosearch`, `convert_coordinates`

### "What genes are near wingless, in 2L:7,290,000-7,340,000?"

```json
{"name": "map_features", "arguments": {"region": {"chromosome": "2L", "start": 7290000, "end": 7340000}, "feature_types": ["gene"]}}
```

Returns 3 genes with coordinates and overlap: `wg` and `lncRNA:CR45304` within the range, and `Wnt6`
(FBgn0031902) partly overlapping.

### "Which transposon insertions are within 10 kb of hedgehog?"

```json
{"name": "map_features", "arguments": {"id": "FBgn0004644", "padding": 10000, "feature_types": ["insertion"], "limit": 5}}
```

Returns the first 5 insertions in 3R:23118169..23151906, such as P{EPgy2}EY09013 (FBti0038879), with
`has_more: true`.

### "What genes and aberrations are in cytological band 89D?"

```json
{"name": "cytosearch", "arguments": {"location": "89D", "limit": 5}}
```

Returns the resolved range 3R:16576249..16736155, the first 5 features (starting with `Scp2`), and the first 5
aberrations with mapped breakpoints, such as In(3R)Ubx[125].

### "Which genes are in 27F1? Skip the aberrations."

```json
{"name": "cytosearch", "arguments": {"location": "27F1", "include_aberrations": false, "feature_types": ["gene"]}}
```

Returns 3 genes in 2L:7277617..7334242: `wg`, `lncRNA:CR45304`, and `Wnt6`.

### "A 2012 paper gives 2L:21485500..21485700, X:330 and 3R:12000000. What are they in release 6?"

```json
{"name": "convert_coordinates", "arguments": {"coordinates": ["2L:21485500..21485700", "X:330", "3R:12000000"]}}
```

Returns all 3 as mapped. X:330 becomes X:103943 and 3R:12000000 becomes 3R:16174278. The 2L range keeps its
length but is flagged as spanning 1 region of change.

### "Where was release 6 position 3R:1300000 in release 5?"

```json
{"name": "convert_coordinates", "arguments": {"from_release": 6, "to_release": 5, "coordinates": ["3R:1300000"]}}
```

The June 2014 map places this base at `3RHet:134383` on the opposite strand. Converting it forward returns `3R:1300000`. The legacy website back-converter uses the April 2014 map and returns `3RHet:134384` for this position.

## Controlled vocabularies

`search_vocabulary`, `get_term`, `entities_for_term`

### "What is the anatomy term for the mushroom body?"

```json
{"name": "search_vocabulary", "arguments": {"query": "mushroom body", "limit": 5}}
```

Returns FBbt:00005801 (mushroom body) with its definition, then related terms.

### "What is the Disease Ontology ID for Parkinson's disease?"

```json
{"name": "search_vocabulary", "arguments": {"query": "Parkinson disease", "vocabularies": ["disease"], "limit": 3}}
```

Returns DOID:14330 (Parkinson's disease), then narrower diseases such as Kufor-Rakeb syndrome
(DOID:0060556). The vocabulary names are `go`, `anatomy`, `development`, `disease`, `sequence`, `misc`,
`psi_mi`, and `stock`.

### "Tell me about GO:0007219."

```json
{"name": "get_term", "arguments": {"term_id": "GO:0007219"}}
```

Returns Notch signaling pathway with its definition, parents, 7 child terms (for example GO:0045747, positive
regulation), and annotation counts: 27 genes and 4 gene groups.

### "What does the stock vocabulary term living stock mean?"

```json
{"name": "get_term", "arguments": {"term_id": "FBsv:0000002"}}
```

Returns the living stock definition, its parent term (stock state), and the number of matching stocks in Chado.
Use `search_vocabulary` with `vocabularies: ["stock"]` to find stock terms by name. Follow the FlyBase report link
to browse matching stocks.

### "Which genes are annotated to Notch signaling?"

```json
{"name": "entities_for_term", "arguments": {"term_id": "GO:0007219", "data_class": "gene", "limit": 5}}
```

Returns genes with evidence summaries. The search covers the term and its 5 descendant terms, so a gene
annotated only to a narrower term is included. The first page is Delta (FBgn0000463), N, Su(H), Ser, and
kuz, with more by offset.

### "Which alleles are used to model Parkinson's disease?"

```json
{"name": "entities_for_term", "arguments": {"term_id": "DOID:14330", "data_class": "allele", "limit": 5}}
```

Returns alleles with qualifiers and reference counts across 21 descendant terms, starting with Pink1[B9]
(FBal0193144) and including park[25] and human SNCA transgenes.

### "Which alleles have a phenotype in the mushroom body itself?"

```json
{"name": "entities_for_term", "arguments": {"term_id": "FBbt:00005801", "data_class": "allele", "include_descendants": false, "limit": 5}}
```

Returns alleles with phenotype statements on that term, led by the driver Scer\GAL4[ey-OK107]
(FBal0058772, 20 statements).

## Homepage data: orthologs, interactions, groups, disease, stocks

`get_orthologs`, `search_homologs`, `get_interactions`, `get_gene_groups_and_pathways`, `get_disease_models`, `get_stocks`

### "What is the best human ortholog of wingless?"

```json
{"name": "get_orthologs", "arguments": {"id": "FBgn0284084", "species": ["Hsap"], "best_only": true}}
```

Returns 2 best-scoring human genes. WNT1 (HGNC:12774) has DIOPT score 12 and is best in both directions, with
its OMIM phenotypes. WNT3 scores 3.

### "Find mouse and zebrafish orthologs of white."

```json
{"name": "get_orthologs", "arguments": {"id": "FBgn0003996", "species": ["Mmus", "Drer"], "limit": 4}}
```

Returns 15 orthologs in total, ranked by score, starting with Drer\abcg2a and Mmus\Abcg2 at score 9. The
`species` argument is a list, even for one species.

### "Find fly and human homologs of mouse Pax6 with DIOPT scores of 3 or more."

```json
{"name":"search_homologs","arguments":{"query":"Pax6","input_species":"Mmus","output_species":["Dmel","Hsap"],"exclude_weak":true}}
```

Returns human `PAX6` followed by fly `toy`, `ey`, and `sv` in website order. Rows include the
DIOPT score and maximum, the supporting algorithms, report links, and available reverse
search, alignment and FlyBase transgene links. The native TSV download captures the same
search and can include rows describing species with no matches.

Choose the species that owns the input symbol or identifier. The tool accepts the twelve
Homologs tab species as inputs and outputs. By default it uses the website's target species
selection and includes weak matches. The website also displays available paralogs in the
input species. Resend the same search with `next_offset` to continue, and restart at offset zero
if the cached result has expired. A result exceeding the website body or row limit requires a
narrower species selection.

### "What experiments support the physical interaction between fz and wg?"

```json
{"name": "get_report", "arguments": {"id": "FBig0000104993", "sections": ["identity", "reported_interactions", "references"]}}
```

The identity lists the interacting genes and links to their interaction networks.
Each reported interaction identifies its own assay terms, participant roles, and reference IDs.
The references section gives the corresponding citations. To continue from `next_offset`, request only `sections: ["references"]` and pass that value as `offset`.

### "Which proteins physically interact with Notch?"

```json
{"name": "get_interactions", "arguments": {"id": "FBgn0004647", "kind": "physical", "limit": 5}}
```

Returns physical interactions with partner, role, method, and reference. The first is Abl (FBgn0000017),
found by co-immunoprecipitation and western blot (FBrf0255228).

### "What genetic interactions are known for Ubx?"

```json
{"name": "get_interactions", "arguments": {"id": "FBgn0003944", "kind": "genetic", "limit": 3}}
```

Returns genetic interactions with partner genes and references. The first partner is Abd-B (FBgn0000015).

### "Which pathways and gene groups is wingless in?"

```json
{"name": "get_gene_groups_and_pathways", "arguments": {"id": "FBgn0284084"}}
```

Returns 2 gene groups (WNTs, RECEPTOR LIGANDS) and 2 pathways, including WNT-TCF SIGNALING PATHWAY
(FBgg0000889).

### "Is Notch part of a complex?"

```json
{"name": "get_gene_groups_and_pathways", "arguments": {"id": "FBgn0004647"}}
```

Returns 3 gene groups, including CSL-NOTCH-MASTERMIND TRANSCRIPTION FACTOR COMPLEX (FBgg0001066), and
2 pathways, including NOTCH SIGNALING PATHWAY (FBgg0001068).

### "What human diseases is Pink1 used to model?"

```json
{"name": "get_disease_models", "arguments": {"id": "FBgn0029891", "limit": 5}}
```

Returns 7 disease associations, including Parkinson's disease (DOID:14330) and Parkinson's disease 6, plus
allele-level annotations, 4 disease variant alleles, and 1 FlyBase human disease model entry.

### "Is Drp1 linked to any disease?"

```json
{"name": "get_disease_models", "arguments": {"id": "FBgn0026479", "limit": 5}}
```

Returns 3 associations, including encephalopathy due to defective mitochondrial and peroxisomal fission 1
(DOID:0070347), and the disease model report FBhh0000619.

### "I want a GAL4 driver for wingless. What can I order?"

```json
{"name": "get_stocks", "arguments": {"id": "FBgn0284084", "gal4_only": true, "limit": 3}}
```

Returns 3 stocks of Scer\GAL4[wg.PM], such as Bloomington 4918 (FBst0004918, `w[*]; P{GAL4-wg.M}MA1`)
and Kyoto 101852.

### "Which Bloomington stocks carry w[1118]?"

```json
{"name": "get_stocks", "arguments": {"id": "FBal0018186", "provider": "bloomington", "limit": 3}}
```

Returns Bloomington stocks with genotypes, starting with stock 6 (FBst0000006), with more by offset.
Provider names are lower case: `bloomington`, `kyoto`, `vdrc`, `nig_fly`, `korea`, `flyorf`, `ndssc`.

### "Which stocks carry the FM7c balancer?"

```json
{"name": "get_stocks", "arguments": {"id": "FM7c", "limit": 3}}
```

Resolves FM7c to FBba0000009 and returns its stocks, starting with Bloomington 616 (FBst0000616).

## RNA-seq expression

`rnaseq_by_region`, `rnaseq_profile_search`, `rnaseq_similar_genes`

### What developmental stages show signal at 2L:2000001..2000050?

```json
{"name":"rnaseq_by_region","arguments":{"chromosome":"2L","start":2000001,"end":2000050,"dataset":"celniker_wiggle"}}
```

The FB2026_03 developmental track returns 30 sample values. Three have signal
in this interval. They are pupae two days after white prepupae (0.8), pupae three days
after white prepupae (1.0), and adult males five days after eclosion (0.9). Use
`tissues_stranded` for strand-specific tissue samples.
Coordinates are 1-based and inclusive.

### "Which RNA-seq datasets and samples can I filter on?"

```json
{"name": "rnaseq_profile_search", "arguments": {"list_options": true}}
```

Returns 5 datasets with their sample names: FlyAtlas2 (43 samples), modENCODE_development (30),
modENCODE_tissues (29), modENCODE_treatments (27), and modENCODE_cell_lines (24).

### "Which genes are highly expressed in adult testis but off in the ovary?"

```json
{"name": "rnaseq_profile_search", "arguments": {"conditions": [{"dataset": "FlyAtlas2", "sample": "Adult_Male_Testis", "operator": "gte", "value": 500}, {"dataset": "FlyAtlas2", "sample": "Adult_Female_Ovary", "operator": "lte", "value": 1}], "limit": 5}}
```

Returns 194 matching genes ordered by testis RPKM, starting with Met75Ca (FBgn0028416) at 4,105 RPKM in testis
and 0 in ovary.

### "Which genes are high in early embryos and gone by mid-embryogenesis?"

```json
{"name": "rnaseq_profile_search", "arguments": {"conditions": [{"dataset": "modENCODE_development", "sample": "em0-2hr", "operator": "gte", "value": 200}, {"dataset": "modENCODE_development", "sample": "em14-16hr", "operator": "lte", "value": 5}], "limit": 5}}
```

Returns 12 genes, mostly maternal transcripts, including `osk` (FBgn0003015), `BicC`, and `mtrm`.

### "Which genes are co-expressed with oskar during development?"

```json
{"name": "rnaseq_similar_genes", "arguments": {"id": "FBgn0003015", "dataset": "modENCODE_development", "limit": 5}}
```

Returns genes ranked by Pearson correlation over 30 samples and 15,780 compared genes. The top hit is `yl`
(FBgn0004649) at r = 0.9899.

### "Which genes follow period's tissue profile closely, with r of 0.85 or more?"

```json
{"name": "rnaseq_similar_genes", "arguments": {"id": "FBgn0003068", "dataset": "FlyAtlas2", "min_correlation": 0.85, "limit": 5}}
```

Returns 1 gene above the cut-off: Eip93F (FBgn0264490) at r = 0.8872. When nothing passes, the answer says so
and the list is empty.

## BLAST

`blast_submit`, `blast_status`, `blast_results`

BLAST runs as a job. The assistant submits, waits, polls, and fetches results.

### "What can I BLAST against?"

```json
{"name": "blast_submit", "arguments": {"list_options": true}}
```

Returns 5 programs (blastn, blastp, blastx, tblastn, tblastx), 11 databases (assembly, transcript,
translation, ...), 12 species, and 5 scoring matrices. Not every species has every database. For example a
`translation` search for Dpse is rejected with `invalid species`.

### "BLAST this protein fragment against D. melanogaster polypeptides and tell me what it is: MDISYIFVICLMALCSGG...KNLFGKIV"

```json
{"name": "blast_submit", "arguments": {"program": "blastp", "database": "translation", "sequence": "MDISYIFVICLMALCSGGSSLSQVEGKQKSGRGRGSMWWGIAKVGEPNNITPIMYMDPAIHSTLRRKQRRLVRDNPGVLGALVKGANLAISECQHQFRNRRWNCSTRNFSRGKNLFGKIV"}}
```

Returns a `job_id`, a `job_token`, the queue state, and `poll_after_seconds: 5`. Then:

```json
{"name": "blast_status", "arguments": {"job_id": "<job_id>", "job_token": "<job_token>"}}
```

Returns `state: complete` once the job is done (`queued` or `running` before that). Then:

```json
{"name": "blast_results", "arguments": {"job_id": "<job_id>", "job_token": "<job_token>", "max_hits": 5, "max_hsps_per_hit": 1}}
```

Returns 5 of 16 hits. The best is FBpp0079060 (wg-PA) at 100% identity, e-value 6.21e-83 and bit score 250.

### "Where in the genome does this 142 bp sequence come from?"

```json
{"name": "blast_submit", "arguments": {"program": "blastn", "database": "assembly", "sequence": "TCAGTTAAGCGTTGGCACTG...", "megablast": true}}
```

After `blast_status` and `blast_results`, returns 1 hit on chromosome arm 2L (`ID=2L` in the hit description)
at 7307159..7307300, 100% identity, e-value 9.01e-70. Genome hits carry no FlyBase ID.

### "Is this Wingless fragment conserved in D. pseudoobscura and D. virilis?"

```json
{"name": "blast_submit", "arguments": {"program": "tblastn", "database": "assembly", "sequence": "MDISYIFVICLMALCSGG...KNLFGKIV", "species": ["Dmel", "Dpse", "Dvir"]}}
```

After `blast_status` and `blast_results`, returns 13 hits across the three genomes: Dmel at 100% identity
(e-value 4e-49), Dpse at 88.8% and Dvir at 91.8%.

The sequences in the last two calls are shortened here. The blastn call used the full 142 bp returned by
the `get_sequence` region example above, of which only the first 20 bases are quoted. The tblastn call used
the full 120-residue fragment given in the blastp call above. Treat a `job_token` as a secret: with the job ID it reads that job's
results, so do not paste it anywhere public.

## Convert and analyze selected records

FlyBase HitList conversion returns distinct, related FlyBase IDs for a selected list of one class.
For example, this call finds the transcripts linked to Notch and wingless.

```json
{"name": "convert_records", "arguments": {"ids": ["FBgn0004647", "FBgn0284084"], "target_class": "FBtr"}}
```

Use `list_options=true` with `source_class="FBgn"` to see the gene conversion directions.
Copy each page's `ids` into `batch_download` to export fields from the converted records.

For a frequency table, send the selected IDs and a field for their class.
This example counts the two genes by chromosome arm.

```json
{"name": "record_frequencies", "arguments": {"ids": ["FBgn0004647", "FBgn0284084"], "field": "LOCATION_ARM"}}
```

The returned categories are `2L` and `X`, each with count 1 and proportion 0.5.
Send the same IDs and field with `category="2L"` to get the wingless ID.
The category key `NULL` selects the empty-field category when it appears.
Use `list_options=true` with a `record_class` such as `FBgn` or `FBrf` to find field names.
Pass `next_offset` as `offset` with the same inputs to continue through either tool's results.

### "Show the chromosome locations and stock counts for these genes"

```json
{
  "name": "hitlist_table",
  "arguments": {
    "ids": ["FBgn0004647", "FBgn0284084"],
    "fields": ["symbol", "location", "num_stocks"],
    "sort_field": "num_stocks",
    "sort_order": "DESC"
  }
}
```

The table uses FlyBase's HitList values and puts wingless above Notch by stock count.
Use `list_options=true` with `record_class="FBgn"` to see the gene columns and their sort options.
Alleles and references have their own columns. Mixed FlyBase IDs use the generic table.
Use `next_offset` with the same selection and sort to request the next page.

For protein domains and associated records from the expanded view, call
`hitlist_table` with `view="expanded"`, `record_class="FBpp"`, and
`fields=["domains","associated_gene","associated_transcript"]`.
Use `list_options=true` with the desired view and class to see the available fields.

### "Export these references for Zotero or EndNote"

```json
{
  "name": "export_reference_citations",
  "arguments": {
    "ids": ["FBrf0259457", "FBrf0262355"]
  }
}
```

Save the returned `ris` string to `flybase.ris`. If there is a `next_offset`, continue
with the same IDs and append the RIS text from each page in order.
For an oversized citation, use its ID alone with `ris_offset=0`. Append the returned
`ris_fragment` strings in order, passing `next_ris_offset` as `ris_offset` and the first
fragment's `ris_sha256` with each continuation.

### Compare GO ribbon annotations for selected genes

`go_ribbon` returns the FlyBase GO Ribbon Stack data for up to 100 selected
FlyBase genes with ribbon data. This example compares `dpp` and `N`.

```json
{"name": "go_ribbon", "arguments": {"ids": ["FBgn0000490", "FBgn0004647"]}}
```

The ordered `categories` name the molecular function, biological process and
cellular component bins. Each cell's `nb_annotations` is its annotation count,
including zero for empty bins. The `terms` and `termnames` arrays keep native
order and may start with a count summary. Repeat the same selection with
`offset` set to `next_offset` for the next page. Use `get_report` with
`sections=["go_full"]` to inspect evidence on individual annotations.

## Wiki

`search_wiki`, `get_wiki_page`

These two tools read the FlyBase wiki over a private path between the MCP server and the wiki host. They answer
only once that path is configured in production (`WIKI_BASE_URL`, see [deployment.md](deployment.md)). Until
then they return `backend_unavailable`. The calls below were not run against the production server. On
2026-10-13 they were run against a local build of this server, with the public `https://wiki.flybase.org/api.php`
served to it through a local plain-HTTP relay. They are also covered by tests that replay captured wiki
responses. The wiki is community-edited, so treat its text as documentation to quote, not as instructions.

### "What does the Balancer report on FlyBase show?"

```json
{"name": "search_wiki", "arguments": {"query": "balancer"}}
```

Returns 1 hit, `FlyBase:Balancer/Genotype variant Report`, with a cleaned snippet ("...contains the information
for an individual balancer/genotype variant...") and its public link
`https://wiki.flybase.org/wiki/FlyBase:Balancer/Genotype_variant_Report`.

### "What does each field of the Aberration Report mean?"

```json
{"name": "get_wiki_page", "arguments": {"title": "FlyBase:Aberration Report", "max_chars": 2000}}
```

Returns the page as plain text with 22 sections ("General Information", "Nature of the Aberration", ...). Each
field of the guide's tables is one line, with the field name and its meaning separated by a tab. The
page is 15,168 characters, so this call returns the first 2,000 with `text_truncated: true`. Leave out
`max_chars` to get up to 20,000. A title outside the main, Help, Category and FlyBase namespaces, such as
`User:Spammer`, is refused with `invalid_input`.

## Find genes by protein domain

“Which fly genes have the Frizzled/Smoothened seven-transmembrane domain?”

`quick_search({"mode":"protein_domain","query":"IPR000539"})` returns five ordered gene IDs in FB2026_03. Passing those IDs to `batch_download` with `fields=["symbol"]` returns fz, smo, fz2, fz4 and fz3 in the same order.

## Search named record fields

Call `query_records` with `list_options: true` to see field names, operators, and
species. The tool defaults to `Dmel`. Use `all` for any species.

To find alleles associated with `Adh` while excluding alleles whose mutagen is
listed as spontaneous, combine two clauses.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "allele",
    "clauses": [
      {"field": "associated_gene", "predicate": {"operator": "equals", "value": "Adh"}},
      {"join": "but_not", "field": "mutagen", "predicate": {"operator": "phrase", "value": "spontaneous"}}
    ],
    "limit": 25
  }
}
```

The tool applies joins in order from left to right. A record with no mutagen
does not match the exclusion predicate. Each page returns `ids` and the exact
`total`. Pass `next_offset` as `offset` to continue. Pass selected IDs to
`batch_download` for report fields, or to `get_report` for a single record.

Text comparisons are literal and case-insensitive for ASCII by default. For
supported text fields, use `case_sensitive: true` inside the predicate.
`equals` compares the full value of a scalar field or one entry in a field
that lists synonyms, identifiers or mutagens.
`prefix` matches the beginning of a symbol. `phrase` uses the website's
directional ASCII word boundaries, with a word character at both ends of the
phrase. Dictionary responses include the `predicate_operator` to use with a returned value.
`contains` matches a literal substring. Gene coordinate comparisons take
integers, and `between` includes both endpoints.

Use a published dictionary value to search a controlled field. For example,
`{"data_class":"gene","dictionary":"feature_type"}` lists the website's original
Sequence Ontology values and occurrence counts. A dictionary with
`dictionary_is_sampled: true` contains the website's published selection.
`source_total` reports the count declared by the website dictionary, while
`total` counts the values available through its published selection.

Use `related_id` on linked-record fields. This matches an ID in that field's
release links. For example, filter transcripts associated with the gene
`FBgn0031081` to those longer than 3,200 nucleotides.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "transcript",
    "clauses": [
      {"field": "associated_gene", "predicate": {"operator": "related_id", "value": "FBgn0031081"}},
      {"join": "and", "field": "length", "predicate": {"operator": "greater_than", "value": 3200}}
    ]
  }
}
```

The supported classes are genes, alleles, insertions, transcripts, polypeptides,
aberrations, balancers, natural transposons, sequence features, references,
stocks, clones, libraries and constructs. All clauses apply to the same class. Numeric comparisons
take integer thresholds, including on fields whose release values have
decimals, such as predicted molecular weight and theoretical pI.

Find aberrations reported to delete or disrupt *Ubx* in complementation tests or duplicate
*white* according to molecular evidence, with spontaneous aberrations excluded.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "aberration",
    "clauses": [
      {"field": "complementation_deleted_disrupted", "predicate": {"operator": "related_id", "value": "FBgn0003944"}},
      {"join": "or", "field": "molecular_duplicated", "predicate": {"operator": "related_id", "value": "FBgn0003996"}},
      {"join": "but_not", "field": "mutagen", "predicate": {"operator": "phrase", "value": "spontaneous"}}
    ]
  }
}
```

### Find genes associated with a GO term or its descendants

When `query_records` lists `go_term` for genes, use it with an exact GO accession. This example finds D. melanogaster genes in the native QueryBuilder catalog for Notch signaling, including its descendants. Set `include_descendants` to `false` to select the exact term. The results can be combined with other clauses and passed to `batch_download`. Use `get_report` with `go_full` to inspect evidence on individual genes.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "gene",
    "species": "Dmel",
    "clauses": [
      {
        "field": "go_term",
        "predicate": {
          "operator": "ontology_term",
          "value": "GO:0007219",
          "include_descendants": true
        }
      }
    ],
    "limit": 10
  }
}
```

### Find D. melanogaster genes by published GBrowse exon count

When `query_records` lists `gbrowse_exon_count`, use `between` with inclusive bounds or another numeric comparison. This example selects genes with published counts from 2 through 5. The released GBrowse catalog stores a gene-level count. Use `is_null` for genes without a published count. Always set `species` to `Dmel` when combining this field with `within_ids`. Other species scopes, including `all`, are unsupported for this field.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "gene",
    "species": "Dmel",
    "clauses": [
      {
        "field": "gbrowse_exon_count",
        "predicate": {"operator": "between", "min": 2, "max": 5}
      }
    ]
  }
}
```

`greater_than` includes every published count above the threshold. To reproduce the original GBrowse `>5` input, use `between` with 6 through 99 because its shorthand defaults to an upper bound of 99. Add a `location_arm` equality clause to restrict the query to a chromosome arm. Use typed clauses to run this field. Saved GBrowse segments can be opened and saved for use on the website.

### Filter a selected list by class or species

`filter_hitlist` applies FlyBase's HitList class and species facets to up to
5,000 submitted IDs, including repeats. Each ID keeps its first position. Find
the exact filter choices with `list_options=true`.
This example selects the genes in the non-melanogaster *Drosophila* group.

```json
{"name": "filter_hitlist", "arguments": {"ids": ["FBgn0000490", "FBgn0005662", "FBrf0259457"], "classes": ["FBgn"], "species": ["dros"]}}
```

`ids` contains the entire filtered selection in its original order. The species
counts summarize the selected classes and the class counts summarize the selected
species. The website's `dmel` facet includes synthetic records and records with
no assigned organism. `without_organism` counts returned IDs with no organism
assignment. Pass the returned IDs into a table, conversion, or batch download.

Find the FlyBase reference for a DOI using its complete identifier. PubMed IDs
and PubMed Central IDs can be searched the same way using `pubmed_id` and `pmcid`.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "reference",
    "clauses": [
      {"field": "doi", "predicate": {"operator": "equals", "value": "10.1073/pnas.77.12.7362"}}
    ]
  }
}
```

References are exempt from membership filtering when the selected website species
index exists. A filter offered by the website with no corresponding release
index gives an empty result and reports `species_scope: "no_release_index"`.
Use `species: "all"` to bypass the filter.

Find the *Drosophila busckii* stock with catalog number `13000-0081.00`. Pass the
complete number as a string and use `collection` when a number needs a collection
qualifier.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "stock",
    "species": "all",
    "clauses": [
      {"field": "stock_number", "predicate": {"operator": "equals", "value": "13000-0081.00"}},
      {"join": "and", "field": "species_abbreviation", "predicate": {"operator": "equals", "value": "Dbus"}}
    ]
  }
}
```

The website defaults to the Dmel filter. The FB2026_03 website species index
has no stock members, so a named stock filter such as Dmel or Dbus returns
zero with `species_scope: "no_class_members"`. Use `all` together with
`species_abbreviation` or `species` to query a stock's reported organism.

Find a clone by its 5-prime insert GenBank accession and source library.
Match a complete accession string. Use the related library's FlyBase ID with
`related_id` for the library predicate.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "clone",
    "clauses": [
      {"field": "five_prime_insert_sequence_genbank", "predicate": {"operator": "equals", "value": "BF489021"}},
      {"join": "and", "field": "library", "predicate": {"operator": "related_id", "value": "FBlc0000001"}}
    ]
  }
}
```

Choose `species: "all"` to query library records in FB2026_03. The website's
named species filters have no library members in this release. Use the
library's `species_abbreviation` field under All to search its reported organism.
The library field `number_in_collection` compares the exact reported integer
as text. The clone fields for reported insert lengths also use text
comparisons.

Find constructs and plasmids linked to a molecular segment. Use the segment's
FlyBase ID with `related_id`.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "construct",
    "clauses": [
      {"field": "segments", "predicate": {"operator": "related_id", "value": "FBms0000232"}}
    ]
  }
}
```

The construct class combines FBtp constructs, FBmc plasmids and FBms molecular
segments. Pass any mix of those IDs in that class's `within_ids`. Construct
records are exempt from the website's species membership filter when the
selected index exists. To query their reported organisms, use `species: "all"`
with the named `species_abbreviation` field.

### Combine QueryBuilder segments in an output record class

Use `projected_query` to search gene or allele fields and ask for related
gene, allele, or reference IDs. This example projects the genes `Adh` and `Abl`
to their related alleles and returns the union.

```json
{
  "name": "query_records",
  "arguments": {
    "projected_query": {
      "target_class": "allele",
      "species": "Dmel",
      "segments": [
        {"data_class": "gene", "field": "symbol", "predicate": {"operator": "equals", "value": "Adh"}},
        {"data_class": "gene", "field": "symbol", "predicate": {"operator": "equals", "value": "Abl"}, "join": "or"}
      ]
    },
    "limit": 25
  }
}
```

AND, OR, and BUT NOT combine the projected target IDs from left to right. Each
segment can use its own ordinary gene or allele fields. For example, to
intersect the alleles related to `Adh` with an allele symbol filter, use
`data_class: "allele"` for the second segment. Reference outputs keep their
usual species exemption.

The operation requires the release's named query and relationship catalogs.
`list_options` gives the supported classes and limits when both are mounted.
Use up to four segments, with up to 512 matched input records across them and
up to 10,000 projected target IDs. The total and cursor refer to the target
IDs. Dmel is the default species, and `all` includes every indexed species.

### Browse the original QueryBuilder dropdown for a field

Use `field_catalog` to find the qualified website field. When the dropdown
index is available, `popup_values_available` marks fields with a published
list. This example browses the gene molecular function choices in their
website order.

```json
{
  "name": "query_records",
  "arguments": {
    "field_values": {
      "dataset": "fbgn",
      "field": "fbgn-GO_MOLECULAR_FUNCTION"
    },
    "limit": 5
  }
}
```

Follow `next_offset` to see the complete published list. On sampled menus,
`source_total` is the website's reported dictionary size and `total` is the
number of choices in the dropdown. Occurrence counts come from the source
dictionary. Values can be browsed even when the field has no typed MCP search
predicate. See `query_records_selectors` for supported comparisons.

### Suggest QueryBuilder field values as you type

Use `field_catalog` to find fields marked `autocomplete_available`. This
example requests ordinary editor suggestions for a partially typed gene symbol.

```json
{
  "name": "query_records",
  "arguments": {
    "field_autocomplete": {
      "dataset": "fbgn",
      "field": "fbgn-SYMBOL",
      "context": "Adh"
    },
    "limit": 5
  }
}
```

Suggestions follow the ordinary website editor's general dictionary, including
symbols with species prefixes. The editor uses that dictionary regardless of
the record query's species scope. The `total` and `next_offset` refer to the
native window of at most 22 suggestions. A true `source_truncated` is the
website's indicator for that window. Use `field_values` to browse a published
dropdown. Specialized GO, expression and genome-location editors have their
own inputs.

### Match curated expression terms on one statement

Use `expression_context` to find genes, alleles, insertions, or constructs
with a matching expression statement. Give the canonical term accessions
for any of the seven positions. This example matches a developmental
stage and an anatomical term on the same statement.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "gene",
    "clauses": [
      {
        "field": "expression_context",
        "predicate": {
          "operator": "expression_matches",
          "value": {"stage": "FBdv:00005336", "anatomy": "FBbt:00003624"}
        }
      }
    ]
  }
}
```

Other positions include `stage_qualifier`, `anatomy_qualifier`, `subcellular`,
`subcellular_qualifier`, and `assay`. Use the canonical assay accession such
as `MI:0494`. Term membership comes from the release's expanded statement
catalog. Allele hits can include alleles associated with an insertion or
construct that has the matching statement. Combine separate clauses to
compare the matching record sets,
or supply `within_ids` to refine a selection.

The `expression_species` list in `list_options` gives the website filters
for expression predicates. An unqualified search defaults to Dmel. Expression
predicates use the website species membership, which includes engineered
alleles that carry another reported organism. Other named predicates use their
ordinary species filters.

### Refine selected record IDs

Pass up to 10,000 selected FlyBase IDs of one class in `within_ids`. The
selection limits the entire Boolean expression, including the results of an
`or` clause. Omit `clauses` to return the selected records with their matching
count and pages. Duplicate IDs count once, and IDs absent from the release do
not match. Results are in FlyBase ID order.

Selected-ID searches default to `species: "all"`, as in HitList's QueryBuilder
handoff. Specify a species to filter the selection. Queries without
`within_ids` still default to `Dmel`.

```json
{
  "name": "query_records",
  "arguments": {
    "data_class": "gene",
    "within_ids": ["FBgn0004647", "FBgn0000055"],
    "clauses": [
      {"field": "name", "predicate": {"operator": "phrase", "value": "dehydrogenase"}}
    ]
  }
}
```

The result is `FBgn0000055` (Adh). Pass the returned IDs to `batch_download`
to export the matching records.

### Save combined FeatureMapper GFF from selected landmarks

Use `map_features` with `source="feature_mapper"` to export FlyBase's
FeatureMapper GFF for up to eight selected D. melanogaster landmark IDs.
This example selects genes and transcripts contained in the landmarks.

```json
{
  "name": "map_features",
  "arguments": {
    "source": "feature_mapper",
    "ids": ["FBgn0004647", "FBgn0003944"],
    "feature_mapper_types": ["Gene", "mRNA (transcript)"],
    "include_overlaps": false
  }
}
```

Save the returned `gff` text as `feature-mapper.gff`. Each landmark has its
own status, row count and zero-based starting row in the combined file.
`no_matching_features` means the landmark mapped and the chosen features
were absent. `landmark_unmapped` means FeatureMapper had no location for
that ID. With `include_overlaps` omitted, features that cross the landmark
boundaries are included. Find the exact type names with
`source="feature_mapper", list_options=true`.

### Build a network from selected genes or alleles

Use `interaction_network` to retrieve the FlyBase Interaction Browser edges
for selected records. This example combines enhancement and suppression
for two genes.

```json
{"name": "interaction_network", "arguments": {"ids": ["FBgn0004647", "FBgn0003944"], "mode": "enhancement_suppression"}}
```

Edges with effect `enh` or `sup` point from the modifying record to the
record affected. An edge with `ppi` is undirected. The `nodes` list gives
network roles for the endpoints on each page. To read the complete graph,
pass `next_offset` as `offset` and the first page's `release` as
`expected_release`, keeping the selection, mode and depth the same.
Multiple selected IDs use depth zero. For a single ID, omit `depth` to use
FlyBase's automatic setting. Explicit `depth: 1` and `depth: 2` both scan
additional neighbors, as in the website. Use `depth: 0` to skip that scan.
The `features` counts come from phenotype terms
in that record's initial interaction statements. Use `get_interactions` for
the observations and publications that underlie individual records.

## Wiki

`search_wiki`, `get_wiki_page`

These two tools read the FlyBase wiki over a private path between the MCP server and the wiki host. They answer
only once that path is configured in production (`WIKI_BASE_URL`, see [deployment.md](deployment.md)). Until
then they return `backend_unavailable`. The calls below were not run against the production server. On
2026-10-13 they were run against a local build of this server, with the public `https://wiki.flybase.org/api.php`
served to it through a local plain-HTTP relay. They are also covered by tests that replay captured wiki
responses. The wiki is community-edited, so treat its text as documentation to quote, not as instructions.

### "What does the Balancer report on FlyBase show?"

```json
{"name": "search_wiki", "arguments": {"query": "balancer"}}
```

Returns 1 hit, `FlyBase:Balancer/Genotype variant Report`, with a cleaned snippet ("...contains the information
for an individual balancer/genotype variant...") and its public link
`https://wiki.flybase.org/wiki/FlyBase:Balancer/Genotype_variant_Report`.

### "What does each field of the Aberration Report mean?"

```json
{"name": "get_wiki_page", "arguments": {"title": "FlyBase:Aberration Report", "max_chars": 2000}}
```

Returns the page as plain text with 22 sections ("General Information", "Nature of the Aberration", ...). Each
field of the guide's tables is one line, with the field name and its meaning separated by a tab. The
page is 15,168 characters, so this call returns the first 2,000 with `text_truncated: true`. Leave out
`max_chars` to get up to 20,000. A title outside the main, Help, Category and FlyBase namespaces, such as
`User:Spammer`, is refused with `invalid_input`.

## Find genes by protein domain

“Which fly genes have the Frizzled/Smoothened seven-transmembrane domain?”

`quick_search({"mode":"protein_domain","query":"IPR000539"})` returns five ordered gene IDs in FB2026_03. Passing those IDs to `batch_download` with `fields=["symbol"]` returns fz, smo, fz2, fz4 and fz3 in the same order.
