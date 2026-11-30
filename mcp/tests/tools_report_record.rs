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

fn bibliography_index(sources: &[&str], extra_owners: &[&str]) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "bibliography-{:032x}.sqlite",
        rand::random::<u128>()
    ));
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(r#"
        CREATE TABLE metadata(key TEXT PRIMARY KEY,value TEXT);
        INSERT INTO metadata VALUES('release','FB_TEST'),('schema_version','1'),('complete','true');
        CREATE TABLE owners(owner TEXT PRIMARY KEY,bundle INTEGER);
        INSERT INTO owners VALUES('FBlc0000001',1),('FBlc0000002',2);
        CREATE TABLE bundles(id INTEGER PRIMARY KEY,groups_json TEXT);
        INSERT INTO bundles VALUES(1,'[{"name":"all","label":"All publications","count":2},{"name":"paper","label":"Research paper","count":2},{"name":"representative","label":"Representative","count":1}]'),
            (2,'[{"name":"all","label":"All publications","count":0}]');
        CREATE TABLE citations(id INTEGER PRIMARY KEY,row_json TEXT);
        CREATE TABLE members(bundle INTEGER,group_name TEXT,ordinal INTEGER,citation INTEGER,PRIMARY KEY(bundle,group_name,ordinal));
        INSERT INTO members VALUES(1,'all',0,2),(1,'all',1,1),(1,'representative',0,3),(1,'paper',0,2),(1,'paper',1,1);
    "#).unwrap();
    for (pk, id, kind) in [
        (1, "FBrf0000001", "paper"),
        (2, "FBrf0000002", "paper"),
        (3, "FBrf0000001", "representative"),
    ] {
        let row =
            json!({"id":id,"type":kind,"title":"Release title","miniref":"A. Author","year":2021});
        db.execute(
            "INSERT INTO citations VALUES(?,?)",
            rusqlite::params![pk, row.to_string()],
        )
        .unwrap();
    }
    let sources: serde_json::Map<_, _> = sources
        .iter()
        .map(|name| ((*name).to_owned(), json!({})))
        .collect();
    db.execute(
        "INSERT INTO metadata VALUES('sources', ?1)",
        [json!(sources).to_string()],
    )
    .unwrap();
    for owner in extra_owners {
        db.execute("INSERT INTO owners VALUES(?1,1)", [owner])
            .unwrap();
    }
    drop(db);
    path
}
const BASE_BIBLIOGRAPHIES: [&str; 5] = ["FBba", "FBgn", "FBlc", "FBpp", "FBtr"];

#[tokio::test]
async fn released_bibliography_pages_and_groups_are_owned_by_the_report() {
    let path = bibliography_index(&BASE_BIBLIOGRAPHIES, &[]);

    let mut cfg = support::test_config();
    cfg.report_bibliography_path = Some(path.clone());
    let c = support::server::client_at(&support::server::start(cfg)).await;
    let args = json!({"id":"FBlc0000001","sections":["bibliography"],"limit_per_section":1});
    let options = call(
        &c,
        "get_report",
        json!({"id":"FBlc0000001","list_options":true}),
    )
    .await;
    assert!(
        options["pageable_sections"]
            .as_array()
            .unwrap()
            .contains(&json!("bibliography"))
    );
    assert!(
        !options["default_sections"]
            .as_array()
            .unwrap()
            .contains(&json!("bibliography"))
    );
    let section = |data: serde_json::Value| data["sections"]["bibliography"].clone();
    let first = section(call(&c, "get_report", args.clone()).await);
    assert_eq!(first["items"][0]["id"], "FBrf0000002");
    assert_eq!(first["next_offset"], 1);
    assert_eq!(first["groups"][1]["count"], 2);
    assert_eq!(first["website_initial_group"], "representative");
    let mut query = args.clone();
    query["offset"] = json!(1);
    let next = section(call(&c, "get_report", query).await);
    assert_eq!(next["items"][0]["id"], "FBrf0000001");
    assert_eq!(next["next_offset"], json!(null));
    let mut query = args.clone();
    query["bibliography_group"] = json!("representative");
    let representative = section(call(&c, "get_report", query.clone()).await);
    assert_eq!(representative["total"], 1);
    assert_eq!(representative["items"][0]["type"], "representative");
    query["bibliography_group"] = json!("missing");
    let invalid = support::server::call_raw(&c, "get_report", query)
        .await
        .unwrap();
    assert_eq!(
        invalid.structured_content.unwrap()["error"],
        "invalid_input"
    );
    let mut query = args;
    query["id"] = json!("FBlc0000002");
    let empty = section(call(&c, "get_report", query).await);
    assert_eq!(empty["total"], 0);
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["website_initial_group"], "all");
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn expanded_bibliography_uses_only_supplied_archives_and_present_subclasses() {
    let mut archives = BASE_BIBLIOGRAPHIES.to_vec();
    archives.extend(["FBtp", "FBsf"]);
    let path = bibliography_index(&archives, &["FBmc0000001", "FBsf0000096789"]);
    let mut cfg = support::test_config();
    cfg.report_bibliography_path = Some(path.clone());
    let c = support::server::client_at(&support::server::start(cfg)).await;
    for (id, expected) in [
        ("FBmc0000001", true),
        ("FBms0000001", false),
        ("FBig0000000001", false),
        ("FBsf0000096789", true),
    ] {
        let options = call(&c, "get_report", json!({"id":id,"list_options":true})).await;
        let sections = options["optional_sections"].as_array().unwrap();
        assert_eq!(
            sections.iter().any(|s| s == "bibliography"),
            expected,
            "{id}"
        );
    }
    for owner in ["FBmc0000001", "FBsf0000096789"] {
        let data = call(
            &c,
            "get_report",
            json!({"id":owner,"sections":["bibliography"],"limit_per_section":1}),
        )
        .await;
        assert_eq!(data["id"], owner);
        assert_eq!(
            data["sections"]["bibliography"]["items"][0]["id"],
            "FBrf0000002"
        );
    }
    let unknown = support::server::call_raw(
        &c,
        "get_report",
        json!({"id":"FBsf9999999999","sections":["bibliography"]}),
    )
    .await
    .unwrap();
    assert!(unknown.is_error.unwrap_or(false));
    assert_eq!(unknown.structured_content.unwrap()["error"], "not_found");
    std::fs::remove_file(path).unwrap();
}

#[tokio::test]
async fn bibliography_rejects_incompatible_archive_lists() {
    for archives in [
        vec!["FBba"],
        vec!["FBba", "FBgn", "FBlc", "FBpp", "FBtr", "FBig"],
    ] {
        let path = bibliography_index(&archives, &[]);
        let mut cfg = support::test_config();
        cfg.report_bibliography_path = Some(path.clone());
        let db = flybase_mcp::backends::chado::Chado::connect(&cfg)
            .await
            .unwrap();
        let error = flybase_mcp::server::app(&cfg, db).unwrap_err();
        assert!(format!("{error:#}").contains("incomplete bibliography classes"));
        std::fs::remove_file(path).unwrap();
    }
}
