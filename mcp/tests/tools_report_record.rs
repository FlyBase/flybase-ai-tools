mod support;
use serde_json::json;
use support::server::{call, client};

#[tokio::test]
async fn cell_line_report() {
    let c = client().await;
    let s = call(&c, "get_report", json!({"id": "FBtc0000150", "sections": ["identity", "properties", "references", "cvterms", "synonyms"], "limit_per_section": 3})).await;
    assert_eq!(s["type"], "cell_line");
    assert_eq!(s["sections"]["identity"]["name"], "S2R+");
    assert_eq!(s["sections"]["identity"]["species"], "Dmel");
    assert!(
        s["sections"]["properties"]["comment"]
            .as_array()
            .unwrap()
            .len()
            > 3
    );
    assert_eq!(s["sections"]["references"]["has_more"], true);
    assert!(
        s["sections"]["cvterms"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["term_id"] == "FBbt:00000052")
    );
    assert!(
        s["sections"]["synonyms"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["name"] == "CVCL_Z831")
    );
}

#[tokio::test]
async fn strain_report() {
    let c = client().await;
    let s = call(&c, "get_report", json!({"id": "FBsn0000001"})).await;
    assert_eq!(s["type"], "strain");
    assert_eq!(s["sections"]["identity"]["name"], "Oregon-R-modENCODE");
    assert_eq!(
        s["sections"]["properties"]["strain_type"],
        json!(["wild type"])
    );
    assert_eq!(s["sections"]["references"]["count_shown"], 2);
}

#[tokio::test]
async fn library_report_with_features() {
    let c = client().await;
    let s = call(
        &c,
        "get_report",
        json!({"id": "FBlc0000001", "sections": ["identity", "features"], "limit_per_section": 3}),
    )
    .await;
    assert_eq!(s["type"], "library");
    assert_eq!(s["sections"]["identity"]["name"], "AT_cDNA");
    assert_eq!(s["sections"]["identity"]["type"], "reagent collection");
    let f = &s["sections"]["features"];
    assert_eq!(f["items"].as_array().unwrap().len(), 3);
    assert_eq!(f["has_more"], true);
    if support::full_db() {
        assert_eq!(f["total"], 22565); // the fixture carries the first 5,000 library_feature rows of this collection
    } else {
        assert!(f["total"].as_u64().unwrap() >= 3);
    }
    assert_eq!(f["items"][0]["type"], "cDNA_clone");
    assert!(f["total"].as_u64().unwrap() >= f["items"].as_array().unwrap().len() as u64);
}

#[tokio::test]
async fn library_total_excludes_obsolete_features() {
    let c = client().await;
    let s = call(
        &c,
        "get_report",
        json!({"id": "FBlc0000418", "sections": ["features"], "limit_per_section": 50}),
    )
    .await;
    let f = &s["sections"]["features"];
    let shown = f["items"].as_array().unwrap().len() as u64;
    assert!(f["total"].as_u64().unwrap() >= shown);
    if support::full_db() {
        // 16,933 library_feature rows, but only 29 link current features; total counts only what features can list.
        assert_eq!(f["total"], 29);
        assert_eq!(shown, 29);
        assert_eq!(f["has_more"], false);
    }
}

#[tokio::test]
async fn library_cvterms_and_props() {
    let c = client().await;
    let s = call(
        &c,
        "get_report",
        json!({"id": "FBlc0000085", "sections": ["cvterms", "properties"]}),
    )
    .await;
    assert!(
        s["sections"]["cvterms"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["term"] == "RNA-Seq")
    );
    assert!(
        s["sections"]["properties"]["description"][0]
            .as_str()
            .unwrap()
            .starts_with("Umbrella record")
    );
}

#[tokio::test]
async fn library_relationships_keep_direction_and_files_keep_owner() {
    let c = client().await;
    let library = call(
        &c,
        "get_report",
        json!({
            "id":"FBlc0000085", "sections":["deposited_files"]
        }),
    )
    .await;
    let file = &library["sections"]["deposited_files"]["items"][0];
    assert_eq!(file["owner_id"], "FBlc0000085");
    assert_eq!(file["file_size"], "1.9 MB");
    assert_eq!(file["file_type"], "wig");
    assert!(
        file["url"]
            .as_str()
            .unwrap()
            .ends_with("/modencode_30devstages.tar.gz")
    );
    if support::full_db() {
        assert_eq!(file["reference_ids"], json!(["FBrf0213330"]));
    }

    let sample = call(
        &c,
        "get_report",
        json!({
            "id":"FBlc0000903", "sections":["relationships","deposited_files"]
        }),
    )
    .await;
    assert_eq!(sample["sections"]["deposited_files"]["items"], json!([]));
    let edges = sample["sections"]["relationships"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(edges.len(), 2);
    assert_eq!(edges[0]["subject"]["id"], "FBlc0000022");
    assert_eq!(edges[0]["relationship"], "assay_of");
    assert_eq!(edges[0]["object"]["id"], "FBlc0000903");
    assert_eq!(edges[1]["subject"]["id"], "FBlc0000903");
    assert_eq!(edges[1]["relationship"], "belongs_to");
    assert_eq!(edges[1]["object"]["id"], "FBlc0003325");
}

#[tokio::test]
async fn long_tail_feature_reports() {
    let c = client().await;
    let chem = call(&c, "get_report", json!({"id": "FBch0000003"})).await;
    assert_eq!(chem["type"], "chemical");
    assert_eq!(chem["sections"]["identity"]["symbol"], "caffeine");
    assert_eq!(chem["sections"]["location"]["located"], false);
    assert!(
        chem["sections"]["properties"]["inchikey"][0]
            .as_str()
            .unwrap()
            .ends_with("UHFFFAOYSA-N")
    );

    let combo = call(&c, "get_report", json!({"id": "FBco0000001"})).await;
    assert_eq!(combo["type"], "split_system_combination");
    let rels = combo["sections"]["components"]["items"].as_array().unwrap();
    assert!(
        rels.iter()
            .any(|r| r["id"] == "FBal0304439" && r["relationship"] == "partially_produced_by")
    );
    assert!(combo["sections"].get("relationships").is_none());

    let og = call(
        &c,
        "get_report",
        json!({"id": "FBog0000245780", "sections": ["identity", "external_links"]}),
    )
    .await;
    assert_eq!(og["type"], "ortholog");
    assert_eq!(og["sections"]["identity"]["species"], "Hsap");
    assert!(
        og["sections"]["external_links"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["database"] == "HGNC" && l["accession"] == "7881")
    );

    let sf = call(
        &c,
        "get_report",
        json!({"id": "FBsf0000096789", "sections": ["location"]}),
    )
    .await;
    assert_eq!(sf["type"], "sequence_feature");
    assert_eq!(sf["sections"]["location"]["chromosome"], "2L");
    assert!(sf["links"]["jbrowse"].is_string());

    for (id, ty) in [
        ("FBcl0000001", "clone"),
        ("FBte0000001", "transposable_element"),
        ("FBmc0000001", "engineered_plasmid"),
    ] {
        let s = call(
            &c,
            "get_report",
            json!({"id": id, "sections": ["identity"]}),
        )
        .await;
        assert_eq!(s["type"], ty, "{id}");
    }
}

#[tokio::test]
async fn molecular_segment_report() {
    let c = client().await;
    let r = call(&c, "get_report", json!({"id":"fbms0000002"})).await;
    assert_eq!(r["type"], "molecular_segment");
    let sections = &r["sections"];
    assert_eq!(sections["identity"]["type"], "cloned_region");
    assert_eq!(sections["identity"]["symbol"], "6.1_P5'(P5',X1)");
    assert!(
        sections["molecular_details"]["items"]
            .as_array()
            .unwrap()
            .contains(&json!({"kind":"kb_length","value":"0.727","references":["FBrf0038720"]}))
    );
    assert!(
        sections["molecular_details"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|detail| detail["value"]
                .as_str()
                .is_some_and(|text| text.contains("π25.1")))
    );
    assert_eq!(
        sections["sequence_extents"]["items"],
        json!([{"accession":"X06779","url":"https://www.ncbi.nlm.nih.gov/entrez/viewer.fcgi?db=nucleotide&tool=FlyBase&val=X06779","start":996,"end":1722,"strand":1}])
    );
    assert_eq!(sections["segments"]["count_shown"], 0);
    let refs = json!({"id":"FBms0000002","sections":["references"],"limit_per_section":1});
    let first = call(&c, "get_report", refs.clone()).await;
    let mut next = refs;
    next["offset"] = first["sections"]["references"]["next_offset"].clone();
    assert_eq!(next["offset"], 1);
    let second = call(&c, "get_report", next).await;
    let mut ids = [
        first["sections"]["references"]["items"][0]["id"]
            .as_str()
            .unwrap(),
        second["sections"]["references"]["items"][0]["id"]
            .as_str()
            .unwrap(),
    ];
    ids.sort();
    assert_eq!(ids, ["FBrf0038720", "FBrf0104946"]);
    assert_eq!(
        second["sections"]["references"]["next_offset"],
        serde_json::Value::Null
    );
}

#[tokio::test]
async fn composite_segment_preserves_order_and_orientation() {
    let c = client().await;
    let r = call(&c, "get_report", json!({"id":"FBms0000011"})).await;
    let data = &r["sections"];
    let parts = data["segments"]["items"].as_array().unwrap();
    assert_eq!(parts.len(), 7);
    assert_eq!(parts[3]["id"], "FBms0000006");
    assert_eq!(parts[3]["rank"], 4);
    assert_eq!(parts[3]["orientations"], json!(["-"]));
    assert_eq!(parts[2]["id"], parts[4]["id"]);
    assert!(
        data["molecular_details"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["url"] == "https://flybase.org/api/sequence/id/FBms0000011/compiled")
    );
}

#[tokio::test]
async fn secondary_ids_belong_to_the_report_owner() {
    let c = client().await;
    for (id, offset, items, next) in [
        ("FBba0000095", 0, json!(["FBba0000134"]), json!(1)),
        ("FBba0000095", 1, json!(["FBba0000148"]), json!(null)),
        ("FBlc0003489", 0, json!(["FBlc0000045"]), json!(null)),
        ("FBlc0003490", 0, json!(["FBlc0000045"]), json!(null)),
        ("FBlc0000001", 0, json!([]), json!(null)),
    ] {
        let data = call(
            &c,
            "get_report",
            json!({"id":id, "sections":["secondary_ids"],
            "limit_per_section":1,"offset":offset}),
        )
        .await;
        let section = &data["sections"]["secondary_ids"];
        assert_eq!(section["items"], items, "{id} at {offset}");
        assert_eq!(section["next_offset"], next);
        assert_eq!(section["has_more"], !next.is_null());
    }
}
