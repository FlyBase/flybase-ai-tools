mod support;
use serde_json::json;
use support::server::{call, call_raw, client};

#[tokio::test]
async fn report_options_advertise_only_sections_that_can_resume() {
    let c = client().await;
    for (id, expected) in [
        ("FBrf0227604", vec![]),
        ("FBsf0000415593", vec!["references", "tss_profile"]),
        (
            "FBal0012701",
            vec!["phenotypes", "references", "variant_consequences"],
        ),
        ("FBgg0000883", vec!["members", "references"]),
        (
            "FBlc0000903",
            vec![
                "cell_lines",
                "deposited_files",
                "features",
                "references",
                "relationships",
                "secondary_ids",
                "strains",
            ],
        ),
        ("FBim0000001", vec!["annotations", "references", "regions"]),
        (
            "FBgn0004647",
            vec![
                "alleles",
                "developmental_proteome",
                "disease_ribbon_all",
                "disease_ribbon_anatomical_entity",
                "disease_ribbon_infection",
                "disease_ribbon_other",
                "disease_ribbon_proliferation",
                "expression",
                "expression_ribbon_anatomy",
                "expression_ribbon_flycellatlas",
                "expression_ribbon_stages",
                "flyatlas2",
                "flyatlas_classic",
                "flycellatlas",
                "genetic_toolkit",
                "knoblich_neural_cells",
                "mirna_flyatlas2",
                "mirna_lai_cell_lines",
                "mirna_lai_development",
                "mirna_lai_tissues",
                "modencode_cell_lines",
                "modencode_development",
                "modencode_tissues",
                "modencode_treatments",
                "protein_domains",
                "references",
                "representative_publications",
                "variant_consequences",
            ],
        ),
        (
            "FBto0000001",
            vec!["constructs", "insertions", "references"],
        ),
    ] {
        let options = call(&c, "get_report", json!({"id": id, "list_options": true})).await;
        assert!(options["type"].is_string());
        assert!(options["default_sections"].is_array());
        assert!(options["optional_sections"].is_array());
        let mut sections: Vec<String> =
            serde_json::from_value(options["pageable_sections"].clone()).unwrap();
        sections.sort();
        assert_eq!(sections, expected, "{id}");
    }
    let error = call_raw(
        &c,
        "get_report",
        json!({"id":"FBrf0227604","sections":["authors"],"offset":1}),
    )
    .await
    .unwrap()
    .structured_content
    .unwrap();
    assert_eq!(error["error"], "invalid_input");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("no pageable sections")
    );
}

#[tokio::test]
async fn allele_report() {
    let c = client().await;
    let s = call(&c, "get_report", json!({"id": "FBal0012701"})).await;
    assert_eq!(s["type"], "allele");
    assert_eq!(s["sections"]["gene"]["id"], "FBgn0004647");
    assert_eq!(s["sections"]["identity"]["symbol"], "N[55e11]");
    assert_eq!(
        s["reference_scope"]["website_bibliography"]["arguments"],
        json!({"mode":"website_fields","record_class":"FBal","fields":["PUBLICATIONS"],"ids":["FBal0012701"]})
    );
    assert!(
        !s["sections"]["phenotype_summary"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(s["sections"]["stock_count"].as_u64().unwrap() >= 1);
    // Homozygous genotypes list the allele twice in feature_genotype; each statement counts once (FB2026_02).
    let visible = s["sections"]["phenotype_summary"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["phenotype"] == "visible")
        .expect("visible phenotype");
    assert!(visible["statements"].as_u64().unwrap() >= 1);
    if support::full_db() {
        assert_eq!(visible["statements"], 31);
    }

    let p = call(
        &c,
        "get_report",
        json!({"id": "FBal0012701", "sections": ["phenotypes"], "limit_per_section": 100}),
    )
    .await;
    let items = p["sections"]["phenotypes"]["items"].as_array().unwrap();
    assert_eq!(items.len(), 100);
    // Rows sharing genotype, phenotype, and reference legitimately differ by qualifiers.
    let rows: std::collections::HashSet<String> = items
        .iter()
        .map(|i| {
            format!(
                "{}|{}|{}|{}",
                i["genotype"], i["phenotype"], i["qualifiers"], i["reference"]
            )
        })
        .collect();
    assert_eq!(rows.len(), items.len(), "duplicate phenotype rows");
}

#[tokio::test]
async fn reference_report() {
    let c = client().await;
    let s = call(&c, "get_report", json!({"id": "FBrf0227604"})).await;
    assert_eq!(s["type"], "reference");
    assert_eq!(s["sections"]["citation"]["pubmed_id"], "25637572");
    assert_eq!(s["sections"]["citation"]["year"], "2015");
    assert!(!s["sections"]["authors"].as_array().unwrap().is_empty());
    assert!(s["sections"]["authors"][0]["surname"].is_string());
}

#[tokio::test]
async fn stock_report() {
    let c = client().await;
    let s = call(&c, "get_report", json!({"id": "FBst0028813"})).await;
    assert_eq!(s["type"], "stock");
    assert!(s["sections"]["identity"]["genotype"].is_string());
    assert_eq!(
        s["sections"]["identity"]["provider"],
        "Bloomington Drosophila Stock Center"
    );
    assert!(
        s["sections"]["components"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["id"] == "FBal0012701")
    );
}

#[tokio::test]
async fn optional_sections() {
    let c = client().await;
    let a = call(
        &c,
        "get_report",
        json!({"id": "FBal0012701", "sections": ["phenotypes", "transgenic_product_class", "insertions", "constructs", "stocks", "references", "synonyms"], "limit_per_section": 3}),
    )
    .await;
    let sec = &a["sections"];
    assert_eq!(sec["phenotypes"]["items"].as_array().unwrap().len(), 3);
    assert_eq!(sec["phenotypes"]["has_more"], true);
    assert_eq!(sec["phenotypes"]["items"][0]["genotype"], "N[55e11]");
    let first = &sec["phenotypes"]["items"][0];
    assert_eq!(first["genotype_feature_ids"], json!(["FBal0012701"]));
    assert_eq!(first["term_id"], "FBbt:00005786");
    assert_eq!(
        first["qualifier_terms"],
        json!([{"id":"FBcv:0000335","name":"germline clone"}])
    );
    assert_eq!(first["reference"], "FBrf0144843");
    let second = call(
        &c,
        "get_report",
        json!({
            "id":"FBal0012701", "sections":["phenotypes"], "limit_per_section":1, "offset":1
        }),
    )
    .await;
    let second = &second["sections"]["phenotypes"];
    assert_eq!(second["items"][0], sec["phenotypes"]["items"][1]);
    assert_eq!(second["next_offset"], 2);

    assert_eq!(sec["stocks"]["items"][0]["id"], "FBst0028813");
    assert_eq!(sec["insertions"]["items"][0]["id"], "FBti0014164");
    assert!(sec["transgenic_product_class"].is_array());
    assert!(sec["constructs"]["items"].is_array());
    assert!(sec["references"]["items"][0].get("is_obsolete").is_none());
    assert!(
        sec["references"]["items"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with("FBrf")
    );
    assert!(
        sec["synonyms"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "N[55e11]")
    );

    let r = call(
        &c,
        "get_report",
        json!({"id": "FBrf0227604", "sections": ["genes", "alleles", "data_types"]}),
    )
    .await;
    let sec = &r["sections"];
    assert!(
        sec["genes"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|g| g["id"] == "FBgn0000463")
    );
    assert!(
        sec["alleles"]["items"][0]["id"]
            .as_str()
            .unwrap()
            .starts_with("FBal")
    );
    assert!(
        sec["data_types"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["type"] == "gene")
    );
}

#[tokio::test]
async fn embryonic_tss_profile_preserves_base_order_and_rounding() {
    let c = client().await;
    let request = |id: &str, offset| json!({"id": id, "sections": ["tss_profile"], "offset": offset, "limit_per_section": 2});
    let result = call(&c, "get_report", request("FBsf0000415593", 19)).await;
    let page = &result["sections"]["tss_profile"];
    assert_eq!(page["dataset_id"], "FBlc0000202");
    assert_eq!(page["profile_strand"], "-1");
    assert_eq!(page["positions"], 270);
    assert_eq!(page["total_read_count"], 399.14);
    assert_eq!(
        page["items"][0],
        json!({"profile_offset":19,"estimated_reads":0,"probability":0.001235})
    );
    assert_eq!(
        page["items"][1],
        json!({"profile_offset":20,"estimated_reads":1,"probability":0.001411})
    );
    assert_eq!(page["next_offset"], 21);
    let exact = call(&c, "get_report", request("FBsf0000415593", 268)).await;
    assert_eq!(exact["sections"]["tss_profile"]["count_shown"], 2);
    assert!(exact["sections"]["tss_profile"]["next_offset"].is_null());
    let end = call(&c, "get_report", request("FBsf0000415593", 269)).await;
    assert_eq!(end["sections"]["tss_profile"]["count_shown"], 1);
    assert!(end["sections"]["tss_profile"]["next_offset"].is_null());
    let other = call(&c, "get_report", request("FBsf0000439629", 0)).await;
    assert_eq!(
        other["sections"].get("tss_profile"),
        Some(&serde_json::Value::Null)
    );
    assert!(other.get("section_errors").is_none());
    let beyond = call(&c, "get_report", request("FBsf0000415593", u32::MAX)).await;
    let empty = &beyond["sections"]["tss_profile"];
    assert_eq!(empty["positions"], 270);
    assert_eq!(empty["items"], json!([]));
    assert!(empty["next_offset"].is_null());
}

#[tokio::test]
async fn graphical_abstracts_are_linked_only_to_their_curated_publications() {
    let c = client().await;
    for (id, assets) in [
        (
            "FBrf0209657",
            json!([{"url":"https://flybase.org/images/graphical_abstracts/Curr_Biol/j.cub.2009.11.062_fx1.jpg"}]),
        ),
        ("FBrf0227604", json!([])),
    ] {
        let report = call(
            &c,
            "get_report",
            json!({"id":id,"sections":["graphical_abstract"]}),
        )
        .await;
        assert_eq!(report["sections"]["graphical_abstract"]["assets"], assets);
    }
}
