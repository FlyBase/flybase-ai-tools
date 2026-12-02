# Examples

These are questions a biologist might type to an assistant connected to the FlyBase MCP server
(`https://mcp.flybase.org/mcp`). Each one shows the tool call the assistant makes and what comes back.
The examples use FlyBase release FB2026_03. IDs and counts can change between releases.

You never have to write these calls yourself. Ask the question in plain language and the assistant picks the
tool. The calls are here so you can see what the server can answer, and so client developers can test it.
Every tool's arguments are listed in [tools.md](tools.md).

Most tools need a FlyBase ID. When you give a symbol or a name, the assistant usually calls `resolve` first and
then passes the ID on. Those extra `resolve` steps are left out below.

## Identify genes, alleles, and other entities

`resolve`, `search`, `validate_ids`, `list_species`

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

### "List every FlyBase publication whose title or short citation contains Drosophila melanogaster."

```json
{"name": "search", "arguments": {"query": "Drosophila melanogaster", "data_class": "reference", "format": "ids", "limit": 5000}}
```

The compact pages contain only FBrf IDs, ordered by the stored publication year descending with
missing years last, then by ID. Pass `next_cursor` as `cursor` with the same query and filters until
it is null. The cursor is valid for the release in the response. Use citation export or a batch
of reference records to retrieve metadata for the IDs you need.

### "Which publications in FlyBase have graphical abstracts?"

```json
{"name": "search", "arguments": {"query": "", "data_class": "reference", "has_graphical_abstract": true, "format": "ids"}}
```

The result covers the release's graphical-abstract catalog. Supply text to narrow the list by
literal title or short-citation text.

### "Which stock is Bloomington 5905?"

```json
{"name": "search", "arguments": {"query": "5905", "data_class": "stock"}}
```

Returns FBst0005905 as the exact match, followed by prefix matches such as 59050.

### "Are these IDs still current: FBgn0000490, FBgn0004644, FBgn0000001, FBgn9999999?"

```json
{"name": "validate_ids", "arguments": {"ids": ["FBgn0000490", "FBgn0004644", "FBgn0000001", "FBgn9999999"]}}
```

Returns one status per input: 3 current (`dpp`, `hh`, `snRNA:4.5S`) and 1 unknown (FBgn9999999).

`validate_ids` accepts up to 50,000 inputs within the 1 MiB request limit. For lists over 500, keep the
same inputs and filters and pass the returned `next_offset` as `offset` until it is `null`. The default
page size is 1,000. Set `limit` to request smaller pages, including for lists of 500 or fewer inputs.
The response keeps input order and duplicates, and `counts` summarizes the rows in the current page.
Standard mode accepts sequence feature IDs such as `FBsf0000439629`. Multiple Chado projections
of one public ID produce one candidate, while an older ID that split into different current IDs
returns all of those IDs.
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

### Which references appear in the allele’s website bibliography?

An allele report’s `identity.paper_count` counts directly cited papers. Its `references` section includes directly linked publications of all types. The website bibliography can also include publications cited on allele properties. Retrieve that list using the website field:

```json
{"name": "batch_download", "arguments": {"mode": "website_fields", "record_class": "FBal", "fields": ["PUBLICATIONS"], "ids": ["FBal0018186"]}}
```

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

### "Get the CDS for a specific Notch transcript."

Use the parent gene ID and select the transcript. A direct transcript ID returns
the full stored transcript.

```json
{"name": "get_sequence", "arguments": {"id": "FBgn0004647", "kind": "cds", "transcript_id": "FBtr0070507"}}
```

The selected N-RA transcript has 8,112 coding bases. The same route accepts
`five_prime_utr`, `three_prime_utr`, `intron`, and `protein` for the selected
isoform. If that isoform has no sequence for the selected kind, the tool
returns `not_found`.

### "Get the sequence of individual exons and UTRs with flanking bases."

Request the coordinates from the transcript report, then pass each wanted
interval to `get_sequence`. The `strand` of each interval determines its FASTA
orientation. Order the intervals from larger to smaller coordinates for a
minus-strand transcript if you want the output in transcript order.

```json
{"name": "get_report", "arguments": {"id": "FBtr0070490", "sections": ["location", "exons", "utrs"]}}
```

For example, the first w-RA exon in transcript order covers X:2796237–2796466
and its 5′ UTR covers X:2796309–2796466. They are both on the minus strand.

```json
{"name": "get_sequence", "arguments": {"padding": 17, "regions": [{"chromosome": "X", "start": 2796237, "end": 2796466, "strand": -1}, {"chromosome": "X", "start": 2796309, "end": 2796466, "strand": -1}]}}
```

The result contains separate padded FASTA records in the submitted order.

### Is this base in an exon or an intron?

The answer can depend on the transcript. At X:19961689, the Nep3-RA
report places the base in its 5′ UTR, and Nep3-RC places it in an intron.

```json
{"name":"get_report","arguments":{"id":"FBtr0070000","sections":["location","utrs","introns"]}}
{"name":"get_report","arguments":{"id":"FBtr0307555","sections":["location","utrs","introns"]}}
```

FlyBase Decorated FASTA combines the features of overlapping models when
styling a base. To identify other transcripts covering that position, use
`map_features` with a single-base region and the relevant transcript types.

### Where are the genome files used by an older publication?

```json
{"name": "batch_download", "arguments": {"mode": "precomputed_files", "list_options": true}}
```

Use `links.dmel_genome_archive` and `genome_archive_layout` to find the directory bearing the requested FlyBase release. FB2016_02 uses Dmel annotation r6.10. FB2026_03 uses r6.69. The directory name identifies the dataset version. An individual sequence header can carry the version of an earlier record.

| Release | Genome features | Intron sequences |
| --- | --- | --- |
| FB2016_02 | [GFF](https://s3ftp.flybase.org/genomes/dmel/dmel_r6.10_FB2016_02/gff/dmel-all-r6.10.gff.gz) | [FASTA](https://s3ftp.flybase.org/genomes/dmel/dmel_r6.10_FB2016_02/fasta/dmel-all-intron-r6.10.fasta.gz) |
| FB2026_03 | [GFF](https://s3ftp.flybase.org/genomes/dmel/dmel_r6.69_FB2026_03/gff/dmel-all-r6.69.gff.gz) | [FASTA](https://s3ftp.flybase.org/genomes/dmel/dmel_r6.69_FB2026_03/fasta/dmel-all-intron-r6.69.fasta.gz) |

Compare the downloaded compressed file against the entry in its own `gff/md5sum.txt` or `fasta/md5sum.txt`. For another release, start at the [Dmel archive index](https://s3ftp.flybase.org/genomes/dmel/).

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

For clone `FBcl0383108`, the published FASTA accession includes `EV594906`.
The clone report’s `relationships` section identifies this as a 3′ EST
and lists the associated gene, CG5969.

With an insertion ID such as `FBti0061710`, choose `source="sequence_downloader"`
for the published insertion accession. Omit `source` to retrieve genomic
sequence at its mapped location with flanking bases. The insertion report
identifies the associated construct (`FBtp`) when known.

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

The June 2014 map places this base at `3RHet:134383` on the opposite strand. Converting it forward returns `3R:1300000`. The FlyBase website back-converter also returns `3RHet:134383`.

A long interval such as R6 `2L:1..23513712` can cross more than 20 map blocks. When a conversion row contains `next_block_offset`, repeat that one coordinate and its release pair with `block_offset` set to the returned value. Append each page’s `blocks` in order. The conversion status and endpoints describe the entire interval on every page. The offset skips that many blocks of the submitted interval. An offset at or beyond the number of overlapping blocks returns an empty block page.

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
regulation), and annotation counts: 27 genes and 4 gene groups. The release-backed
`external_references` section lists the Reactome cross-reference and the OBO definition
citations, plus QuickGO and AmiGO term viewers.

### What do the Fly Cell Atlas values count?

Use the gene report’s `flycellatlas` section for the high-level cell-type mean and percentage expressing. For individual clusters, the released single-cell expression table defines mean expression over cells with detectable expression and spread over all cells in the cluster. The high-level export does not specify how it weights clusters. For numbers of assayed and expressing cells, consult the primary atlas. [FlyBase download definitions](https://wiki.flybase.org/wiki/FlyBase:Downloads_Overview)

### How should I interpret an obsolete GO term?

`get_term` returns the published ontology’s `ontology_history`. The `consider` IDs are unranked alternatives. Check their definitions against the original evidence. `replaced_by` records explicit replacements.

### How many methods support a proposed ortholog?

`get_orthologs.score` counts supporting algorithms. To report a fraction, use `search_homologs` for the same query direction and species pair and read the matched row’s `score` and `max_score`. Species can have different denominators. For a null score or an unavailable denominator, report only what the source supplies.

### "What evidence supports a negated MAPK cascade annotation?"

```json
{"name": "get_term", "arguments": {"term_id": "GO:0000165", "annotation_view": "go_evidence", "gene_id": "FBgn0265998", "go_qualifier": "involved_in", "negated": true}}
```

Returns the negated annotation of Doa, its genetic interaction evidence, and
its FlyBase publication FBrf0130184.

### "Which FlyBase interaction groups use the two-hybrid method?"

```json
{"name": "get_term", "arguments": {"term_id": "MI:0018", "annotation_view": "statements"}}
{"name": "get_term", "arguments": {"term_id": "MI:0018", "annotation_view": "records", "annotation_key": "MI:0018", "record_class": "FBig", "limit": 5}}
```

The first call finds the exact two-hybrid annotation group and its record counts. The
second follows the group key and class code to page through interaction group reports.

### "What does the stock vocabulary term living stock mean?"

```json
{"name": "get_term", "arguments": {"term_id": "FBsv:0000002"}}
```

Returns the living stock definition, its parent term (stock state), and the number of matching stocks in Chado.
Use `search_vocabulary` with `vocabularies: ["stock"]` to find stock terms by name.
Call `get_term` with `annotation_view: "direct_fields"` to find the published stock-state group.
Use the returned key and `record_class: "FBst"` in the `records` view to page its stock IDs.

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
selection and includes weak matches. A Dmel-to-Dmel search can return paralogs. The website
leaves both best-match flags blank on those displayed rows. Use `links.native_tsv` for the
exported flags and gene symbols as recorded in the native download. Resend the same search
with `next_offset` to continue, and restart at offset zero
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

### "How are l(2)efl disease terms grouped in the FlyBase gene report?"

```json
{"name": "get_report", "arguments": {"id": "FBgn0011296", "sections": ["disease_ribbon_all"], "limit_per_section": 100}}
```

The ribbon returns categories in report order, including zero-count categories.
Each count is the number of distinct Disease Ontology terms assigned to that
category. For example, dilated cardiomyopathy 1II appears under both
cardiovascular system and thoracic. Use the individual ribbon sections for
infection, anatomical entity, proliferation or other disease categories. Use
`get_disease_models` to read underlying allele annotations and references.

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

### What is the RNA-seq signal across each exon of net-RB?

Retrieve the exon coordinates for the exact transcript ID. Pass them to
`rnaseq_by_region` as an ordered list of regions. This example lists the
reverse-strand exons in transcription order.

```json
{"name":"get_report","arguments":{"id":"FBtr0290323","sections":["location","exons"]}}
{"name":"rnaseq_by_region","arguments":{"dataset":"tissues_stranded","regions":[{"chromosome":"2L","start":87020,"end":87387},{"chromosome":"2L","start":82421,"end":84277}]}}
```

Each window has its own mean for every indexed sample. The shared `subsets` field
lists samples in dataset order. Strand-specific keys end in `.+` or `.-`; both
are returned independently. A numeric zero is an indexed mean. A sample missing
from a window's `signals` object has no catalog entry for that chromosome.
The output keeps the supplied window order, including repeated or overlapping
windows. Use up to 20 windows totaling 100,000 bases or fewer.

The website's gene-based RNA-Seq by Region lookup expands mRNA exon rows
across the gene's isoforms. To compare such distinct exon intervals, list the
gene's transcripts, select the mRNA records, retrieve their exon coordinates and
combine equal intervals.
Keep different endpoints separate, even when the windows overlap. Use one
transcript report when the question concerns a specific isoform.

### Which cell-line samples have coverage in this interval, and where does OSS signal change?

```json
{"name":"rnaseq_by_region","arguments":{"list_options":true,"dataset":"cell_lines_stranded"}}
{"name":"rnaseq_by_region","arguments":{"dataset":"cell_lines_stranded","chromosome":"2L","start":2459700,"end":2459750}}
{"name":"rnaseq_by_region","arguments":{"mode":"runs","dataset":"cell_lines_stranded","sample":"OSS.+","chromosome":"2L","start":2459700,"end":2459750}}
```

The regional mean for the positive OSS strand on FB2026_03 is 2.2.
Each run gives the inclusive first and last base with the same linear RNA-seq
coverage value on the FlyBase mapper's integer scale. An indexed all-zero
interval returns an explicit zero run. A sample with no index for that
chromosome returns `status="no_catalog_entry"` and an empty list.
Cell-line and treatment means integrate the runs over every base in the interval
and truncate to one decimal place. Developmental and tissue means retain the
website region mapper’s calculation, including its behavior at sparse catalog
boundaries. Use `treatments_stranded` for the published treatment samples and their strand keys.

### "Which genomic base carries MachiBase embryo 5′-end signal?"

```json
{"name":"rnaseq_by_region","arguments":{"dataset":"machibase_tss","mode":"runs","sample":"embryo_plus","chromosome":"2L","start":8894,"end":8895}}
```

For FB2026_03, the plus-strand signal rises from zero at 8894 to 10 at 8895.
Use `dataset="rampage_tss"` for the developmental RAMPAGE series and
`list_options=true` with a dataset to obtain its exact sample keys.
These two regional datasets report FlyBase's positive linear track units for each
strand. Values are scaled and can saturate. The genomic positions correct the
one-base leftward displacement documented in the [FlyBase track guide](https://wiki.flybase.org/wiki/FlyBase:JBrowse_Tracks#Transcription_Start_Sites).
For the integrated embryonic TSS feature experiment, use the `tss_profile` section of
`get_report`.

### "Which FlyAtlas2 microRNA measurements cover the digestive system?"

```json
{"name":"rnaseq_by_region","arguments":{"list_options":true,"native_track":"topoview_flyatlas2_small_digestive_system"}}
```

The result gives the public compressed WIG archive and maps each sample to its
exact member filename. FlyAtlas2 total RNA and microRNA use separate sample
files. Queries with `list_options=true` list all installed native track keys,
including Lai small RNAs, third-instar Knoblich CNS coverage and the three
cutoffs for the Oliver aggregate. Each source describes its own units and file
conventions.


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

The hosted worker returns structured hits and alignment segments. A null `downloads` field means the job provides no raw output links. `max_hits` and `max_hsps_per_hit` control how many results are shown. This example returns 5 of 16 hits. The best is FBpp0079060 (wg-PA) at 100% identity, e-value 6.21e-83 and bit score 250.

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
`sections=["go_full"]` to see the evidence, source reference (`reference_id`) and
polarity (`negated`) of individual annotations. A negated annotation carries
`NOT` in its qualifier. The default `go_summary` lists positive terms.
For example, the full report for Doa (`FBgn0265998`) records
`NOT|involved_in` for MAPK cascade (`GO:0000165`), citing `FBrf0130184`.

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

## Filter a selected list by class or species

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

## Search text in a selected bibliography

```json
{"name": "filter_hitlist", "arguments": {"ids": ["FBrf0042038", "FBrf0000001", "FBrf0264159"], "reference_query": "Notch"}}
```

This returns `FBrf0042038` and `FBrf0264159` in the order you supplied them. The
FlyBase reference index searches bibliography text across the selected IDs. It can
match indexed abstract and author text as well as titles. Provide up to 5,000 exact
FBrf IDs and a query of 1–256 characters. Each ID is considered once. The result
includes `total` distinct submitted IDs and `matched` IDs. An empty result means
there were no matches in the submitted selection. If the index is unavailable or
its release cannot be verified, the tool returns an error. Use the returned IDs
with `export_reference_citations` to save the matching citations.

## Save combined FeatureMapper GFF from selected landmarks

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

For features upstream of a landmark, use its strand-aware flank. For example,
`get_sequence(id="FBgn0003996", kind="upstream", padding=10000)` returns
`X:2796467..2806466` on the minus strand of *white*. Use the chromosome and
inclusive endpoints in the FeatureMapper region. The same workflow accepts
`kind="downstream"`. Set `include_overlaps` to false to select only features
entirely within the window.

```json
{"name":"map_features","arguments":{"source":"feature_mapper","region":{"chromosome":"X","start":2796467,"end":2806466},"feature_mapper_types":["Gene"],"include_overlaps":true}}
```


## Build a network from selected genes or alleles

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
`expected_release`, keeping the selection, mode, depth and feature the same.
Multiple selected IDs use depth zero. For a single ID, omit `depth` to use
FlyBase's automatic setting. Explicit `depth: 1` and `depth: 2` both scan
additional neighbors, as in the website. Use `depth: 0` to skip that scan.
The `features` counts come from phenotype terms in a single record's initial
interaction statements. For example, after reading features for Notch in
combined mode, copy the exact `wing` label into `feature`.

```json
{"name": "interaction_network", "arguments": {"ids": ["FBgn0004647"], "mode": "enhancement_suppression", "depth": 2, "feature": "wing"}}
```

Both scans follow statements carrying the selected term. Selecting `wing` uses
the exact source label. Related labels such as `wing disc` are separate
selections. The `features` map still reports the original seed counts. Use
`get_interactions` for observations and publications.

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

## Protein domain annotations

Request the `domains` section of `get_report` with a polypeptide ID such as `FBpp0070483`. Each hit includes its amino-acid interval, accessions, InterPro abbreviation (`abbrev`) and domain `classification`. An unavailable label is returned as JSON null. Follow `next_offset` for additional hits in protein-position order.

### All products of a gene

Call `get_report` with a gene ID and `sections=["protein_domains"]` to retrieve domain annotations for all current FlyBase proteins linked to its current transcripts. Each row identifies the transcript and protein. The section’s `record_scope` identifies both transcripts and proteins as current FlyBase records. A current protein with no recorded domain has a row with `domain: null`. A gene with no linked protein returns an empty first page. Request the section alone and follow `next_offset` until it is null.

Domain coordinates are 1-based inclusive amino acid positions on the named protein. A transcript can link to multiple products. Read the FBpp on each domain row to identify its owner. The representative protein in the transcript summary describes only one of those products. For an individual protein, use its `domains` section directly.

## Embryonic transcription start site profiles

For a modENCODE embryonic transcription start site, request the optional
`tss_profile` sequence-feature report section. The example returns two
consecutive positions from the profile of a minus-strand peak.

```json
{"name":"get_report","arguments":{"id":"FBsf0000415593","sections":["tss_profile"],"offset":19,"limit_per_section":2}}
```

The section identifies the embryonic dataset (FBlc0000202), the strand in the
released profile, its length in bases and the total TSS read count. Each row
contains a zero-based offset from the beginning of the stored profile, its
probability and an estimated read count obtained by multiplying probability by
total TSS read count and rounding to the nearest integer. Offsets follow the
stored order for both strands. The profile and current genome annotation can
differ in strand or span, so use these offsets within the source profile. Follow `next_offset` to read the remaining
positions. An unrelated sequence feature returns a null profile. The
developmental RAMPAGE signal is a separate dataset.

### Which alleles are in the Notch gene toolkit, and how are they ranked?

```json
{"name":"get_report","arguments":{"id":"FBgn0004647","sections":["genetic_toolkit"]}}
```

Each row gives the allele, its category and its paper, stock and publication counts for this gene. An allele can qualify in several categories. Ranks use those three counts in that order, highest first. Tied alleles share a rank, including alleles with zero stocks. Every page includes the member count and number tied for first in each category. Use `next_offset` to retrieve the remaining rows. The toolkit compares the stored species-qualified gene symbol when it classifies genomic rescues, including rescue alleles for genes from other species.

### Which expression images are linked to this construct? Which constructs link to the same image?

```json
{"name":"get_report","arguments":{"id":"FBtp0099993","sections":["expression_images"]}}
{"name":"resolve","arguments":{"query":"VFB_00069345","data_class":"construct"}}
```

The construct report gives the label and Virtual Fly Brain identifier for each published expression image. The reverse example returns two constructs linked to the same image. A shared image can depict expression of the combination. The same link on two constructs does not establish an image for every combination containing either component. Physical construct diagrams are separate.

### Which records belong to a split-system combination?

Use `get_report` on FBco0000005 with `sections=["components","references"]` for its two component alleles and three publications. To find the stock carrying the combination, pass its FBco ID to `convert_records` with `target_class="FBst"`. The component alleles have their own stocks and publications. To inspect a component’s role, convert its allele ID to FBto and read the experimental tool’s `uses` and `constructs` sections. Match the original allele ID in the construct rows to find its regulatory regions and the references supporting its relationship to the experimental tool.

### Which stocks are recorded for features in a cytological band?

For band 21A, use `cytosearch` with `mapping_source="both"` and `band_source="website"`. In FB2026_03, page through the features and use `convert_records` on each supported feature individually (FBab, FBal, FBba, FBco, FBgn or FBti) with `target_class="FBst"` to preserve ownership. Each stock’s `get_report` identity gives its provider and stock number.

For a wide interval, keep the same window and follow the catalog's `next_offset` until it is null, including past 10,000 rows. For example, `cytosearch(location="2R:17256340..19329550", mapping_source="both", mapping_classes=["translocation_or_transposition_breakpoint"])` includes the legacy mapping for `FBab0007188` in FB2026_03. Its source endpoints are reversed. Keep the default `include_partial=true` to retain mappings whose stored endpoints cannot classify their overlap. Splitting this interval into smaller searches can omit the record entirely. For stock-filtered results in the browser, use [FlyBase CytoSearch](https://flybase.org/cytosearch). If the feature ID is already known, use `convert_records(ids=["FBab0007188"], target_class="FBst")`. The standard database overlap search retains its 2 Mb limit and uses different mapping sources.



### Which expression tools match both a developmental stage and an anatomical term?

```json
{"name":"find_expression_tools","arguments":{"stage":"FBdv:00005336","anatomy":"FBbt:00003684"}}
```

The larval-stage and adult-mushroom-body terms match 33 associated alleles in FB2026_03. Both terms must occur in one indexed expression pattern, which includes the ancestors of its annotated terms. The anatomical match includes the anatomical context recorded in the “of” field. For subcellular locations the FB2026_03 index contains 20 FBbt terms. Set `result_type="observations"` to inspect the original insertion or construct, the expression ID, the source annotation and its publications. You can narrow those rows to a returned allele with `allele_id`.

For curated split-system combinations, set `result_type="split_system_combinations"`. Each row distinguishes all component alleles from the components that matched. A publication supporting expression of one component supports that component’s observation. Consult the combination report for publications on the combined genotype.

### Follow a breakpoint or dataset association

For `FBab0046162`, request `get_report` with `sections: ["named_breakpoints"]`.
Each item is one named chromosome breakpoint on that aberration. Its locations
stay together, including alternate Chado location groups. A breakpoint with
no sequence mapping has an empty locations list. `start` and `end` use FlyBase
display coordinates. `fmin` and `fmax` preserve the underlying Chado bounds.

On aberrations and constructs, request `sections: ["associated_datasets"]` for
the directly linked dataset IDs, names, roles and total. For example,
`FBtp0165699` belongs to the reagent collection `FBlc0003844`.
An `experimental_design` association identifies a different use of a feature.

To find the gene associated with dataset `FBlc0000309`, call:

```json
{"name":"get_report","arguments":{"id":"FBlc0000309","sections":["features"],"library_feature_class":"FBgn"}}
```

The class filter applies before counting and paging. The gene is `FBgn0001325`
(Kr). For strains or cell lines associated with the same dataset, request the
`strains` or `cell_lines` section. These sections follow direct links on the
selected dataset. Use `relationships` to find related studies. Page each section
separately using its returned `next_offset`.

### Which publication has a graphical abstract, and can I select it in Fast-Track Your Paper?

For a known publication, request `get_report(id="FBrf0209657", sections=["graphical_abstract"])`.
The release supplies the image URL for this paper. A publication without a recorded graphical abstract returns an empty asset list.
Use `community_curation` on the same report for a live read from the public Fast-Track Your Paper picker. Inspect the curation status, existing-submission flag and publication type separately. A paper's pickability describes this step of the form. Continue in the linked application to submit information.

### Where does the same syntenic block lie in two genomes?

Use `map_features(source="synteny", id="syntenic_block:1015")` for the Dmel X and Dpse XL_group1a intervals. Set `species="Dpse"` to query in the other direction, or pass a source interval such as `region={"chromosome":"XL_group1a","start":921513,"end":921513}` with that species. Both endpoints are inclusive. Without a block or interval, follow `next_offset` to enumerate blocks mapped to current landmarks on both genomes. A null relative orientation means the release lacks the strand information needed to infer it. These intervals describe conserved blocks and cannot map individual bases through an alignment.
