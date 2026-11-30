# JBrowse interval features

`map_features(source="jbrowse", list_options=true)` lists available D. melanogaster Release 6 tracks. Select one track and an explicit 1-based inclusive `region` with `chromosome`, `start`, and `end`. For example, query:

```json
{
  "source": "jbrowse",
  "track": "repeat_region",
  "region": {"chromosome": "2L", "start": 9726, "end": 9775}
}
```

`repeat_region` is the RepeatMasker GFF3 track. `rescue_fragment` contains the rescue-fragment GFF3 track. `agr_variants` contains the FlyBase VCF for the Alliance. Regions can span up to 500,000 bases. Rows are ordered by start position and then source-file order. The result carries the interval and the original tab-separated record. GFF3 results include the source strand. The VCF interval starts at POS and ends at INFO/END when present, or at POS plus the length of REF minus one. An insertion can overlap only its reference anchor. The original record retains the allele and consequence fields. The linked public artifact supplies headers and whole-track downloads. The SHA-256 identifies the compressed source used for the configured release.

Use `next_offset` to continue with the same track and interval. A page can hold up to 100 records. Large records can cause a page to end earlier to fit the response budget. The structured result is limited to 256 KiB. The MCP also sends a text copy for clients that use text content, so the complete JSON-RPC response can be larger. A valid interval with no matching records returns an empty list.

## Build and deploy

Run the builder against the data tree from the pinned FlyBase website release. It reads the Dmel assembly FAI, both compressed GFF3s, and the compressed Alliance VCF. It validates coordinates against the reference and preserves the upstream record text in a sealed SQLite index.

```bash
python3 scripts/build_jbrowse_features.py \
  --source-root "$website_release_data" \
  --release "$FLYBASE_RELEASE" \
  --output jbrowse-features.sqlite > jbrowse-features-receipt.json
```

Check the output SHA-256 and source digests in the receipt before staging. Mount the new immutable file read-only under `FLYBASE_MCP_JBROWSE_FEATURES_PATH`. The app validates the index schema and release and rejects SQLite sidecars. Leave the setting unset on servers without this artifact.

Smoke-test `list_options=true`, the example RepeatMasker query, a rescue fragment at 2L:9359..9408, and the Alliance VCF at 2L:2000362. Compare the output to the same release's indexed assets. Verify that a single-base query at a feature endpoint still returns that record, the adjacent base does not, and paged rows do not repeat or skip.
