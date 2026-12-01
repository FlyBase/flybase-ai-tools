mod support;
use serde_json::json;
use support::server::{call, client};

#[tokio::test]
async fn transcript_default_sections() {
    let c = client().await;
    let s = call(&c, "get_report", json!({"id": "FBtr0070507"})).await;
    assert_eq!(s["type"], "transcript");
    let sec = &s["sections"];
    assert_eq!(sec["identity"]["symbol"], "N-RA");
    assert_eq!(sec["identity"]["type"], "mRNA");
    assert!(sec["identity"]["length"].as_u64().unwrap() > 0);
    if support::full_db() {
        assert_eq!(sec["identity"]["length"], 10150); // FB2026_02
    }
    assert_eq!(sec["gene"]["id"], "FBgn0004647");
    assert_eq!(sec["location"]["chromosome"], "X");
    let exons = sec["exons"].as_array().unwrap();
    assert_eq!(exons.len(), 9);
    assert_eq!(exons[0]["start"], 3134870);
    assert_eq!(exons[0]["end"], 3135827);
    assert_eq!(sec["cds"]["segments"].as_array().unwrap().len(), 9);
    assert_eq!(sec["cds"]["segments"][0]["start"], 3135668);
    assert!(sec["cds"]["length"].as_u64().unwrap() > 0);
    assert!(s["links"]["jbrowse"].as_str().unwrap().contains("loc=X:"));
}

/// A non-coding transcript has no CDS segments and a null coding length.
#[tokio::test]
async fn noncoding_transcript_cds_length_is_null() {
    let c = client().await;
    let s = call(
        &c,
        "get_report",
        json!({"id": "FBtr0344909", "sections": ["identity", "cds"]}),
    )
    .await;
    assert_eq!(s["sections"]["identity"]["type"], "ncRNA");
    let cds = &s["sections"]["cds"];
    assert!(cds["segments"].as_array().unwrap().is_empty(), "{cds}");
    assert_eq!(cds.get("length"), Some(&serde_json::Value::Null), "{cds}");
}

#[tokio::test]
async fn transcript_polypeptide_section() {
    let c = client().await;
    let s = call(
        &c,
        "get_report",
        json!({"id": "FBtr0070507", "sections": ["polypeptide", "utrs", "introns"]}),
    )
    .await;
    assert_eq!(s["sections"]["polypeptide"]["id"], "FBpp0070483");
    assert!(s["sections"]["polypeptide"]["length"].as_u64().unwrap() > 0);
    if support::full_db() {
        assert_eq!(s["sections"]["polypeptide"]["length"], 2703); // FB2026_02
    }
    assert_eq!(
        s["sections"]["utrs"]["five_prime"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(s["sections"]["introns"].as_array().unwrap().len(), 8);
}

#[tokio::test]
async fn polypeptide_default_sections() {
    let c = client().await;
    let s = call(
        &c,
        "get_report",
        json!({"id": "FBpp0070483", "limit_per_section": 5}),
    )
    .await;
    assert_eq!(s["type"], "polypeptide");
    let sec = &s["sections"];
    assert_eq!(sec["identity"]["symbol"], "N-PA");
    assert_eq!(sec["identity"]["molecular_weight"], "288851.1");
    assert_eq!(sec["gene"]["id"], "FBgn0004647");
    assert_eq!(sec["transcript"]["id"], "FBtr0070507");
    assert!(sec["length"].as_u64().unwrap() > 0);
    if support::full_db() {
        assert_eq!(sec["length"], 2703); // FB2026_02
    }
    let d = &sec["domains"];
    assert_eq!(d["items"].as_array().unwrap().len(), 5);
    assert_eq!(d["has_more"], true);
    assert_eq!(d["items"][0]["name"], "EGF-like domain");
    assert_eq!(d["items"][0]["abbrev"], "EGF");
    assert_eq!(d["items"][0]["classification"], "Domain");
    assert!(d["items"][0]["start"].as_u64().unwrap() >= 1);
    if support::full_db() {
        assert_eq!(d["items"][0]["start"], 61); // FB2026_02
    }
    assert!(
        d["items"][0]["accessions"]
            .as_str()
            .unwrap()
            .contains("INTERPRO:IPR000742")
    );
    // Per-exon domain parts (FB2026_03+) carry no accessions and must not appear.
    assert!(
        d["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["accessions"].is_string()),
        "{d}"
    );
}

#[tokio::test]
async fn polypeptide_domain_pages_follow_the_report_order() {
    let c = client().await;
    let id = "FBpp0070483";
    let whole = call(
        &c,
        "get_report",
        json!({"id":id,"sections":["domains"],"limit_per_section":5}),
    )
    .await;
    let first = call(
        &c,
        "get_report",
        json!({"id":id,"sections":["domains"],"limit_per_section":2}),
    )
    .await;
    let cursor = &first["sections"]["domains"]["next_offset"];
    assert_eq!(cursor, 2);
    let second = call(
        &c,
        "get_report",
        json!({"id":id,"sections":["domains"],"limit_per_section":3,"offset":cursor}),
    )
    .await;
    assert_eq!(
        second["sections"]["domains"]["next_offset"],
        whole["sections"]["domains"]["next_offset"]
    );
    let items = whole["sections"]["domains"]["items"].as_array().unwrap();
    assert_eq!(first["sections"]["domains"]["items"], json!(items[..2]));
    assert_eq!(second["sections"]["domains"]["items"], json!(items[2..5]));
    let last = call(
        &c,
        "get_report",
        json!({"id":id,"sections":["domains"],"offset":9999}),
    )
    .await;
    assert_eq!(last["sections"]["domains"]["items"], json!([]));
    assert_eq!(
        last["sections"]["domains"]["next_offset"],
        serde_json::Value::Null
    );
}

#[tokio::test]
async fn polypeptide_external_links() {
    let c = client().await;
    let s = call(
        &c,
        "get_report",
        json!({"id": "FBpp0070483", "sections": ["external_links"]}),
    )
    .await;
    let links = s["sections"]["external_links"].as_array().unwrap();
    assert!(
        links
            .iter()
            .any(|l| l["database"] == "UniProt/Swiss-Prot" && l["accession"] == "P07207")
    );
}

#[tokio::test]
async fn gene_domain_page_keeps_the_transcript_and_protein() {
    let c = client().await;
    let args = json!({"id":"FBgn0004647","sections":["protein_domains"],"limit_per_section":2});
    let result = call(&c, "get_report", args.clone()).await;
    let page = &result["sections"]["protein_domains"];
    assert_eq!(page["next_offset"], 2);
    let product = call(
        &c,
        "get_report",
        json!({"id":"FBpp0070483", "sections":["domains"], "limit_per_section":3}),
    )
    .await;
    let hits = &product["sections"]["domains"]["items"];
    for index in 0..2 {
        let row = &page["items"][index];
        assert_eq!(row["transcript_id"], "FBtr0070507");
        assert_eq!(row["protein_id"], "FBpp0070483");
        assert_eq!(row["domain"], hits[index]);
    }
    let mut continuation = args;
    continuation["offset"] = page["next_offset"].clone();
    let next = call(&c, "get_report", continuation).await;
    assert_eq!(
        next["sections"]["protein_domains"]["items"][0]["domain"],
        hits[2]
    );
}

#[tokio::test]
async fn all_cad_rb_products_are_reported_even_without_domain_annotations() {
    let c = client().await;
    let result = call(
        &c,
        "get_report",
        json!({
            "id":"FBgn0000251", "sections":["protein_domains"], "limit_per_section":100
        }),
    )
    .await;
    let scope = &result["sections"]["protein_domains"]["record_scope"];
    assert_eq!(scope["protein_is_obsolete"], false);
    assert_eq!(scope["transcript_is_obsolete"], false);
    assert!(
        scope["domain_null_means"]
            .as_str()
            .unwrap()
            .contains("current protein")
    );
    let rb: Vec<_> = result["sections"]["protein_domains"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["transcript_id"] == "FBtr0081413")
        .collect();
    assert!(
        rb.iter()
            .any(|row| row["protein_id"] == "FBpp0002383" && row["domain"].is_null())
    );
    assert!(
        rb.iter()
            .any(|row| row["protein_id"] == "FBpp0089336" && row["domain"]["start"].is_number())
    );
    let domainless = call(
        &c,
        "get_report",
        json!({"id":"FBpp0002383","sections":["domains"]}),
    )
    .await;
    assert_eq!(domainless["sections"]["domains"]["items"], json!([]));
    assert_eq!(
        domainless["sections"]["domains"]["next_offset"],
        serde_json::Value::Null
    );
    let noncoding = call(
        &c,
        "get_report",
        json!({"id":"FBgn0266625","sections":["protein_domains"]}),
    )
    .await;
    assert_eq!(noncoding["sections"]["protein_domains"]["items"], json!([]));
}
