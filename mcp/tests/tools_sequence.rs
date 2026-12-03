mod support;
use serde_json::json;
use sha2::{Digest, Sha256};
use support::server::CallResultExt;
use support::server::{call, call_raw, client};

#[tokio::test]
async fn region_plus_strand_length_and_coords() {
    let c = client().await;
    let s = call(
        &c,
        "get_sequence",
        json!({"region": {"chromosome": "X", "start": 3134870, "end": 3134969}}),
    )
    .await;
    assert_eq!(s["length"], 100);
    assert_eq!(s["coordinates"], "X:3134870..3134969(+)");
    assert!(
        s["fasta"]
            .as_str()
            .unwrap()
            .starts_with(">X:3134870..3134969")
    );
    // FlyBase Sequence Downloader, FB2026_03 (Dmel r6.57).
    assert_eq!(
        s["sequence"],
        concat!(
            "ACAGATCGCTTTTTTCCAGTGGACGAAACGGTTGTGAAAGCGGACGAGCGTTAGGCAGAC",
            "GAACCTGGAAAGCGCAGAGCACAGTTCTCAACATTTATTT"
        )
    );
}

#[tokio::test]
async fn region_minus_strand_is_reverse_complement() {
    let c = client().await;
    let plus = call(
        &c,
        "get_sequence",
        json!({"region": {"chromosome": "X", "start": 3134870, "end": 3134969}}),
    )
    .await;
    let minus = call(
        &c,
        "get_sequence",
        json!({"region": {"chromosome": "X", "start": 3134870, "end": 3134969, "strand": -1}}),
    )
    .await;
    let p = plus["sequence"].as_str().unwrap();
    let m = minus["sequence"].as_str().unwrap();
    assert_eq!(m.len(), 100);
    assert_eq!(flybase_mcp::backends::seq::reverse_complement(p), m);
    assert_eq!(minus["coordinates"], "X:3134870..3134969(-)");
}

#[tokio::test]
async fn region_over_cap_is_limit_exceeded() {
    let c = client().await;
    let r = call_raw(
        &c,
        "get_sequence",
        json!({"region": {"chromosome": "X", "start": 1, "end": 600000}}),
    )
    .await
    .unwrap();
    assert_eq!(r.json()["error"], "limit_exceeded");
}

#[tokio::test]
async fn large_region_omits_inline_sequence() {
    let c = client().await;
    let s = call(
        &c,
        "get_sequence",
        json!({"region": {"chromosome": "X", "start": 1, "end": 200000}}),
    )
    .await;
    assert_eq!(s["length"], 200000);
    assert!(s.get("sequence").is_none());
    assert!(s["fasta"].as_str().unwrap().len() > 200000);
}

#[tokio::test]
async fn transcript_and_protein_match_website_fasta() {
    let c = client().await;
    // SHA-256 of the unwrapped residues from the FB2026_03 website FASTA.
    for (id, length, sha256) in [
        (
            "FBtr0070507",
            10_150,
            "db39432d63956c72c8a5b134885303e0d6dc78bbc1b0e1e659fe650ccd7bd226",
        ),
        (
            "FBpp0071769",
            502,
            "c5195a9849f4ab137afb6f24892d96c8afcaa7e6795f3eda75398f98b5e7aea6",
        ),
    ] {
        let s = call(&c, "get_sequence", json!({"id": id})).await;
        assert_eq!(s["id"], id);
        assert_eq!(s["length"], length, "{id}");
        let mut fasta = s["fasta"].as_str().unwrap().lines();
        assert!(fasta.next().unwrap().starts_with(&format!(">{id}")));
        let sequence: String = fasta.collect();
        if length <= flybase_mcp::tools::sequence::INLINE_SEQ_MAX {
            assert_eq!(s["sequence"].as_str().unwrap(), sequence, "{id}");
        } else {
            assert!(
                s.get("sequence").is_none(),
                "large sequence should not be duplicated inline"
            );
        }
        assert_eq!(format!("{:x}", Sha256::digest(&sequence)), sha256, "{id}");
    }
}

#[tokio::test]
async fn direct_transcript_kind_cannot_silently_return_the_wrong_sequence() {
    let c = client().await;
    let id = "FBtr0070507";
    let direct = call(&c, "get_sequence", json!({"id": id})).await;
    let transcript = call(&c, "get_sequence", json!({"id": id, "kind": "transcript"})).await;
    assert_eq!(transcript["fasta"], direct["fasta"]);

    for id in [id, "FBtr0344909"] {
        let result = call_raw(&c, "get_sequence", json!({"id": id, "kind": "cds"}))
            .await
            .unwrap();
        assert_eq!(result.is_error, Some(true));
        let data = result.json();
        assert_eq!(data["error"], "invalid_input");
        assert!(data["message"].as_str().unwrap().contains("transcript_id"));
        assert!(data.get("sequence").is_none());
    }

    let cds = call(
        &c,
        "get_sequence",
        json!({"id": "FBgn0004647", "kind": "cds", "transcript_id": id}),
    )
    .await;
    assert_eq!(cds["records"][0]["transcript_id"], id);
    assert_eq!(cds["records"][0]["length"], 8112);

    let noncoding = call_raw(
        &c,
        "get_sequence",
        json!({"id": "FBgn0266625", "kind": "cds", "transcript_id": "FBtr0344909"}),
    )
    .await
    .unwrap();
    assert_eq!(noncoding.is_error, Some(true));
    let data = noncoding.json();
    assert_eq!(data["error"], "not_found");
    assert!(
        data["message"]
            .as_str()
            .unwrap()
            .contains("no cds sequence")
    );
}

#[tokio::test]
async fn gene_cds_per_isoform() {
    let c = client().await;
    let s = call(
        &c,
        "get_sequence",
        json!({"id": "FBgn0004647", "kind": "cds"}),
    )
    .await;
    let recs = s["records"].as_array().unwrap();
    assert!(recs.len() >= 2);
    for r in recs {
        let seq: String = r["fasta"].as_str().unwrap().lines().skip(1).collect();
        assert_eq!(seq.len() % 3, 0, "CDS length must be a multiple of 3");
        assert!(seq.starts_with("ATG"));
        assert_eq!(r["kind"], "cds");
    }
}

#[tokio::test]
async fn fbte_is_invalid_input_and_upstream_needs_padding() {
    let c = client().await;
    let r = call_raw(&c, "get_sequence", json!({"id": "FBte0000001"}))
        .await
        .unwrap();
    assert_eq!(r.json()["error"], "invalid_input");
    let r = call_raw(
        &c,
        "get_sequence",
        json!({"id": "FBgn0004647", "kind": "upstream"}),
    )
    .await
    .unwrap();
    assert_eq!(r.json()["error"], "invalid_input");
}

#[tokio::test]
async fn unsequenced_scaffold_is_not_found_not_a_crash() {
    let c = client().await;
    // 3_groupMISC is a Dpse golden_path feature with NULL seqlen and NULL residues.
    let r = call_raw(
        &c,
        "get_sequence",
        json!({"region": {"chromosome": "3_groupMISC", "start": 1, "end": 10}, "species": "Dpse"}),
    )
    .await
    .unwrap();
    assert_eq!(r.is_error, Some(true));
    let s = r.json();
    assert_eq!(s["error"], "not_found");
    assert!(
        s["message"]
            .as_str()
            .unwrap()
            .contains("3_groupMISC has no stored sequence"),
        "{s}"
    );
}

#[tokio::test]
async fn unstranded_feature_returns_forward_strand() {
    let c = client().await;
    for id in ["FBsf0000428056", "FBti0067132"] {
        let s = call(&c, "get_sequence", json!({"id": id})).await;
        assert_eq!(s["strand"], 0, "{s}");
        assert!(s["coordinates"].as_str().unwrap().ends_with("(.)"), "{s}");
        assert!(s["length"].as_u64().unwrap() > 0);
        assert_eq!(s["id"], id);
    }
    let r = call_raw(
        &c,
        "get_sequence",
        json!({"id": "FBsf0000428056", "kind": "upstream", "padding": 100}),
    )
    .await
    .unwrap();
    let s = r.json();
    assert_eq!(s["error"], "invalid_input");
    assert!(
        s["message"].as_str().unwrap().contains("invalid kind"),
        "{s}"
    );
    let plus = call(&c, "get_sequence", json!({"id": "FBgn0004647"})).await;
    assert_eq!(plus["strand"], 1);
}

#[tokio::test]
async fn oversized_gene_kind_is_limit_exceeded_naming_transcript_id() {
    let c = client().await;
    // dpy has 16 mRNAs totalling about 919 kb of transcript sequence.
    let r = call_raw(
        &c,
        "get_sequence",
        json!({"id": "FBgn0053196", "kind": "transcript"}),
    )
    .await
    .unwrap();
    let s = r.json();
    assert_eq!(s["error"], "limit_exceeded", "{s}");
    let msg = s["message"].as_str().unwrap();
    assert!(msg.contains("transcript_id"), "{msg}");
    assert!(msg.contains("16 isoforms"), "{msg}");
    assert!(msg.contains("FBtr"), "{msg}");
    // Selecting one isoform fits; above INLINE_SEQ_MAX only FASTA is returned.
    let one = call(
        &c,
        "get_sequence",
        json!({"id": "FBgn0053196", "kind": "transcript", "transcript_id": "FBtr0332345"}),
    )
    .await;
    let recs = one["records"].as_array().unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(one["truncated"], false);
    assert!(
        recs[0]["fasta"].as_str().unwrap().len() > 60_000,
        "{}",
        recs[0]["length"]
    );
}

fn translate(cds: &str) -> String {
    const BASES: &str = "TCAG";
    const AA: &str = "FFLLSSSSYY**CC*WLLLLPPPPHHQQRRRRIIIMTTTTNNKKSSRRVVVVAAAADDEEGGGG";
    cds.as_bytes()
        .chunks(3)
        .filter(|c| c.len() == 3)
        .map(|c| {
            let idx = c
                .iter()
                .map(|b| BASES.find(*b as char).unwrap())
                .fold(0, |acc, i| acc * 4 + i);
            AA.as_bytes()[idx] as char
        })
        .collect()
}

#[tokio::test]
async fn minus_strand_cds_translates_to_stored_protein() {
    let c = client().await;
    let s = call(
        &c,
        "get_sequence",
        json!({"id": "FBgn0003996", "kind": "cds", "transcript_id": "FBtr0070490"}),
    )
    .await;
    let recs = s["records"].as_array().unwrap();
    assert_eq!(recs.len(), 1);
    let cds: String = recs[0]["fasta"].as_str().unwrap().lines().skip(1).collect();
    assert_eq!(recs[0]["length"], 2064);
    assert_eq!(cds.len(), 2064);
    assert!(cds.starts_with("ATG"));
    assert!(cds.ends_with("TAG"));
    assert_eq!(cds.len() % 3, 0);
    let p = call(
        &c,
        "get_sequence",
        json!({"id": "FBgn0003996", "kind": "protein", "transcript_id": "FBtr0070490"}),
    )
    .await;
    let protein = p["records"][0]["sequence"].as_str().unwrap();
    let translated = translate(&cds);
    assert!(translated.ends_with('*'));
    assert_eq!(translated.trim_end_matches('*'), protein);
}

#[tokio::test]
async fn bulk_sequence_validates_batches_before_requiring_the_release_index() {
    let c = client().await;
    for args in [
        json!({"ids": []}),
        json!({"region": {"chromosome":"X", "start":1, "end":10}, "strand":-1}),
        json!({"id": "FBgn0000017", "strand": -1}),
        json!({"ids": ["FBgn0000017", "FBtr0070507"]}),
        json!({"ids": ["FBgn0000017"], "id": "FBgn0000017"}),
        json!({"ids": ["FBgn0000017"], "kind": "protein"}),
        json!({"regions": [{"chromosome":"X", "start":1, "end":10}], "species":"Dsim"}),
        json!({"regions": [{"chromosome":"X", "start":0, "end":10}]}),
    ] {
        let result = call_raw(&c, "get_sequence", args).await.unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(result.json()["error"], "invalid_input");
    }
    for args in [
        json!({"ids": vec!["FBgn0000017"; 51]}),
        json!({"regions": [{"chromosome":"X", "start":1, "end":500001}]}),
    ] {
        let result = call_raw(&c, "get_sequence", args).await.unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(result.json()["error"], "limit_exceeded");
    }
    let result = call_raw(&c, "get_sequence", json!({"ids": ["FBgn0000017"]}))
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(result.json()["error"], "backend_unavailable");
}

fn bulk_index_fixture(path: &std::path::Path) {
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;

    let compress = |bytes: &[u8]| {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    };
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch(
        "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE records (id TEXT PRIMARY KEY, bytes INTEGER NOT NULL, fasta BLOB NOT NULL);
         CREATE TABLE chromosomes (name TEXT PRIMARY KEY, length INTEGER NOT NULL);
         CREATE TABLE genome (name TEXT, block INTEGER, residues BLOB, PRIMARY KEY (name, block));
         INSERT INTO metadata VALUES ('schema', '1'), ('release', 'FB_TEST'), ('complete', 'true');
         INSERT INTO chromosomes VALUES ('X', 6);",
    )
    .unwrap();
    db.execute(
        "INSERT INTO genome VALUES ('X', 0, ?1)",
        [compress(b"ACgTTA")],
    )
    .unwrap();
    for (id, residues) in [
        ("FBgn0000001", "ATC"),
        ("FBgn0000002", "GTA"),
        ("FBtr0000001", "ACT"),
        ("FBpp0000001", "MLA"),
    ] {
        let fasta = format!(">{id} species=Dmel; \n{residues}\n");
        db.execute(
            "INSERT INTO records VALUES (?1, ?2, ?3)",
            rusqlite::params![id, fasta.len() as i64, compress(fasta.as_bytes())],
        )
        .unwrap();
    }
    let large_header = format!(">FBgn0000003 {}\nA\n", "\"".repeat(132_000));
    db.execute(
        "INSERT INTO records VALUES ('FBgn0000003', ?1, ?2)",
        rusqlite::params![large_header.len() as i64, compress(large_header.as_bytes())],
    )
    .unwrap();
}

#[tokio::test]
async fn bulk_sequence_serves_exact_fasta_from_a_release_matched_index() {
    let path =
        std::env::temp_dir().join(format!("bulk-index-{:032x}.sqlite", rand::random::<u128>()));
    bulk_index_fixture(&path);
    let mut cfg = support::test_config();
    cfg.bulk_sequence_path = Some(path.clone());
    let mut mismatched = cfg.clone();
    mismatched.release = "OTHER_RELEASE".into();
    let chado = flybase_mcp::backends::chado::Chado::connect(&mismatched)
        .await
        .unwrap();
    let error = flybase_mcp::server::app(&mismatched, chado).err().unwrap();
    assert!(
        error
            .to_string()
            .contains("incompatible bulk sequence release")
    );

    let c = support::server::client_at(&support::server::start(cfg)).await;
    let tool = c
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .find(|tool| tool.name == "get_sequence")
        .unwrap();
    for field in ["id", "region", "ids", "regions", "strand"] {
        assert!(
            tool.input_schema["properties"][field].is_object(),
            "{field}"
        );
    }

    let ids = call(
        &c,
        "get_sequence",
        json!({"ids": ["FBgn0000002", "FBgn0000000", "FBgn0000001", "FBgn0000002"]}),
    )
    .await;
    assert_eq!(
        ids["fasta"],
        concat!(
            ">FBgn0000001 species=Dmel; \nATC\n",
            ">FBgn0000002 species=Dmel; \nGTA\n",
            ">FBgn0000000 not found\n\n",
        )
    );
    assert_eq!(ids["species"], "Dmel");
    assert_eq!(ids["release"], "FB_TEST");
    assert_eq!(ids["record_count"], 2);
    assert_eq!(ids["missing_count"], 1);
    assert_eq!(ids["truncated"], false);
    for (id, kind, residues) in [
        ("FBtr0000001", "transcript", "ACT"),
        ("FBpp0000001", "protein", "MLA"),
    ] {
        let body = call(&c, "get_sequence", json!({"ids": [id], "kind": kind})).await;
        assert_eq!(body["fasta"], format!(">{id} species=Dmel; \n{residues}\n"));
    }

    let minus = json!({"chromosome": "chrX", "start": 1, "end": 2});
    let regions = call(
        &c,
        "get_sequence",
        json!({"padding": 3, "strand": -1, "regions": [
            minus,
            {"chromosome": "X", "start": 4, "end": 8, "strand": 1},
            {"chromosome": "X", "start": 5, "end": 2},
            {"chromosome": "X", "start": 11, "end": 2},
            minus,
        ]}),
    )
    .await;
    assert_eq!(
        regions["fasta"],
        concat!(
            ">X:1-5(-)\nAAcGT\n",
            ">X:1-11(+)\nACgTTA\n",
            ">X:2-5(-)\nAAcG\n",
            ">X:8-5(-) not found: Failed to retrieve sequence.\n",
            ">X:1-5(-)\nAAcGT\n",
        )
    );
    assert_eq!(regions["record_count"], 4);
    assert_eq!(regions["missing_count"], 1);

    let oversized = call_raw(&c, "get_sequence", json!({"ids": ["FBgn0000003"]}))
        .await
        .unwrap();
    assert_eq!(oversized.is_error, Some(true));
    assert_eq!(oversized.json()["error"], "limit_exceeded");
    std::fs::remove_file(path).unwrap();
}
