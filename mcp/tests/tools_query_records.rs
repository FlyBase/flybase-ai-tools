mod support;

use rusqlite::Connection;
use serde_json::{Value, json};
use support::{
    server::{call, call_raw, client, client_at, start},
    test_config,
};

struct CatalogPath(std::path::PathBuf);

impl Drop for CatalogPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn catalog(path: &std::path::Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(include_str!("../data/query_records_schema.sql"))
        .unwrap();
    db.execute_batch(
        "INSERT INTO metadata VALUES
            ('schema', '4'), ('release', 'FB_TEST'), ('gene_rows', '4'), ('allele_rows', '4'),
            ('insertion_rows', '1'), ('transcript_rows', '3'), ('polypeptide_rows', '1'),
            ('aberration_rows', '1'), ('balancer_rows', '1'),
            ('natural_transposon_rows', '1'), ('sequence_feature_rows', '3'),
            ('reference_rows', '2'), ('stock_rows', '2'), ('clone_rows', '2'), ('library_rows', '2'),
            ('construct_rows', '3');
         INSERT INTO records(id, data_class, species, symbol, name, location_min) VALUES
            ('FBgn0000055', 'gene', 'Dmel', 'Adh', 'Alcohol dehydrogenase', 14615552),
            ('FBgn0004647', 'gene', 'Dmel', 'N', 'Notch', 3134870),
            ('FBgn0130000', 'gene', 'Dsim', 'Dsim\\Adh', null, 3800),
            ('FBgn0024618', 'gene', 'Dmel', 'ms(1)S21', 'ms(1)S21', null);
         INSERT INTO records(id, data_class, species, symbol, associated_gene, associated_gene_id, mutagen) VALUES
            ('FBal0000308', 'allele', 'Dmel', 'Adh[nAus]', 'Adh', 'FBgn0000055', 'spontaneous'),
            ('FBal0000332', 'allele', 'Dmel', 'Adh[n1]', 'Adh', 'FBgn0000055', 'ethyl methanesulfonate'),
            ('FBal0000333', 'allele', 'Dmel', 'Adh[n2]', 'Adh', 'FBgn0000055', null),
            ('FBal0003776', 'allele', 'Dmel', 'w[review]', 'w', 'FBgn0003996', '3H-thymidine\nspontaneous');
         INSERT INTO records(id, data_class, species, symbol) VALUES
            ('FBti0000010', 'insertion', 'Dmel', 'example insertion'),
            ('FBtr0070000', 'transcript', 'Dmel', 'Nep3-RA'),
            ('FBtr0307554', 'transcript', 'Dmel', 'Nep3-RB'),
            ('FBpp0070000', 'polypeptide', 'Dmel', 'Nep3-PA'),
            ('FBab0005463', 'aberration', 'Dmel', 'In(3LR)TM3'),
            ('FBba0000051', 'balancer', 'Dmel', 'TM3-P{Delta2-3}'),
            ('FBte0001207', 'natural_transposon', 'Dmel', 'TART-B'),
            ('FBsf0000001963', 'sequence_feature', 'Dmel', 'RE19698'),
            ('FBsf0000159861', 'sequence_feature', 'Dmel', 'Ance-protein_bind-2');
         INSERT INTO records(id, data_class, species, symbol, species_member) VALUES
            ('FBtr0089686', 'transcript', 'Dmel', 'Crmp-RA', 0),
            ('FBsf0000118447', 'sequence_feature', 'Dmel', 'Ance site', 0);
         INSERT INTO records(id, data_class, species, species_member) VALUES
            ('FBrf0035550', 'reference', null, 1),
            ('FBrf0036286', 'reference', null, 1),
            ('FBst0000002', 'stock', 'Dmel', 0),
            ('FBst0200009', 'stock', 'Dbus', 0);
         INSERT INTO records(id, data_class, species, symbol, species_member) VALUES
            ('FBcl0296897', 'clone', 'Dmel', 'AT24711', 1),
            ('FBcl0702888', 'clone', 'Dpse', 'Dpse clone', 1),
            ('FBlc0000001', 'library', 'Dmel', 'AT_cDNA', 0),
            ('FBlc0000029', 'library', 'Dmel', 'Example library', 0),
            ('FBmc0002959', 'construct', 'Ssss', 'Example plasmid', 0),
            ('FBms0000232', 'construct', 'Dmel', 'Example segment', 0),
            ('FBtp0000078', 'construct', 'Ssss', 'Example construct', 1);
         INSERT INTO named_values VALUES
            ('FBcl0296897', 'five_prime_insert_sequence_genbank', 'BF489021
AA012345.1'),
            ('FBcl0296897', 'library', 'FBlc0000001'),
            ('FBcl0296897', 'symbol_synonyms', 'First synonym
Second synonym'),
            ('FBlc0000001', 'symbol_synonyms', 'Library alias
Alternate library alias'),
            ('FBcl0296897', 'computed_genes', 'FBgn0011244'),
            ('FBlc0000001', 'species_abbreviation', 'Dmel'),
            ('FBlc0000029', 'species_abbreviation', 'Dmel'),
            ('FBlc0000029', 'number_in_collection', '142200000'),
            ('FBmc0002959', 'segments', 'FBms0000232'),
            ('FBtp0000078', 'segments', 'FBms0000232
FBms0000234'),
            ('FBms0000232', 'species_abbreviation', 'Dmel'),
            ('FBtp0000078', 'has_image', 'yes'),
            ('FBrf0035550', 'doi', '10.1073/pnas.77.12.7362'),
            ('FBrf0035550', 'pubmed_id', '6784121'),
            ('FBrf0035550', 'year', 1980),
            ('FBrf0036286', 'year', 1981),
            ('FBrf0035550', 'authors', 'M.A. Muskavitch
D.S. Hogness'),
            ('FBrf0036286', 'authors', 'M.A. Muskavitch'),
            ('FBst0000002', 'stock_number', '2'),
            ('FBst0200009', 'stock_number', '13000-0081.00'),
            ('FBst0000002', 'species_abbreviation', 'Dmel'),
            ('FBst0200009', 'species_abbreviation', 'Dbus'),
            ('FBgn0000055', 'name_synonyms', 'First alias\nSecond alias'),
            ('FBtr0070000', 'associated_gene', 'FBgn0031081'),
            ('FBtr0307554', 'associated_gene', 'FBgn0031081'),
            ('FBtr0070000', 'length', 3537),
            ('FBtr0307554', 'length', 3100),
            ('FBpp0070000', 'predicted_mw', 89.8),
            ('FBba0000051', 'parent_aberration', 'FBab0005463'),
            ('FBsf0000001963', 'sequence_length', 297),
            ('FBsf0000118447', 'associated_gene', 'FBgn0012037'),
            ('FBsf0000159861', 'associated_gene', 'FBgn0012037');
         INSERT INTO known_fields VALUES ('gene', 'antibody_information'), ('stock', 'email'),
            ('reference', 'pubmed_abstract'), ('clone', 'genus'), ('construct', 'total_size');
         INSERT INTO dictionary_catalog VALUES ('allele', 'mutagen', 2, 3, 'fixture');
         INSERT INTO dictionary VALUES
            ('allele', 'mutagen', 0, 'ethyl methanesulfonate', 1),
            ('allele', 'mutagen', 1, 'spontaneous', 1);",
    )
    .unwrap();
    for species in include_str!("../data/query_records_website_species.txt").lines() {
        db.execute(
            "INSERT INTO website_species VALUES (?, ?)",
            rusqlite::params![species, !matches!(species, "Aech" | "Pbar")],
        )
        .unwrap();
    }
    let profile = include_str!("../data/query_records_fields.tsv");
    for line in profile.lines().filter(|line| !line.starts_with('#')) {
        let cells: Vec<_> = line.split('\t').collect();
        let [class, field, website, _, _, label, dictionary, _, _] = cells.as_slice() else {
            panic!("invalid fixture field {line}");
        };
        db.execute(
            "INSERT INTO field_catalog VALUES (?, ?, ?, ?, 1)",
            [class, field, label, website],
        )
        .unwrap();
        if *dictionary == "yes" && (*class, *field) != ("allele", "mutagen") {
            db.execute(
                "INSERT INTO dictionary_catalog VALUES (?, ?, 1, 1, 'fixture')",
                [class, field],
            )
            .unwrap();
            db.execute(
                "INSERT INTO dictionary VALUES (?, ?, 0, 'value', 1)",
                [class, field],
            )
            .unwrap();
        }
    }
}

fn condition(field: &str, operator: &str, value: Value) -> Value {
    json!({"field": field, "predicate": {"operator": operator, "value": value}})
}

fn expression_catalog(path: &std::path::Path) {
    let db = Connection::open(path).unwrap();
    db.execute_batch(include_str!("../data/query_expression_schema.sql"))
        .unwrap();
    db.execute_batch(
        "INSERT INTO metadata VALUES
             ('schema','1'), ('release','FB_TEST'), ('complete','true'),
             ('species_filter_sha256','fixture'), ('statement_count','3'),
             ('terms_rows','8'), ('hits_rows','6'), ('record_ids_rows','5'), ('membership_rows','4');
         INSERT INTO record_ids VALUES
             ('FBgn0004647','gene'), ('FBgn0000055','gene'), ('FBal0000308','allele'),
             ('FBti0000010','insertion'), ('FBtp0000078','construct');
         INSERT INTO membership VALUES
             ('Dmel','FBgn0004647'), ('Dmel','FBgn0000055'),
             ('Dmel','FBal0000308'), ('Dmel','FBti0000010');
         INSERT INTO terms VALUES
             (1,'FBdv:00005336',1),(3,'FBbt:00003624',1),(2,'FBcv:0000005',1),
             (1,'FBdv:00005336',2),(3,'FBbt:00005095',2),
             (1,'FBdv:00005369',3),(3,'FBbt:00003624',3),(7,'MI:0494',3);
         INSERT INTO hits VALUES
             (1,'FBgn0004647'), (1,'FBal0000308'), (1,'FBti0000010'), (1,'FBtp0000078'),
             (2,'FBgn0000055'), (3,'FBgn0000055');",
    )
    .unwrap();
}

#[tokio::test]
async fn expression_terms_match_one_statement_and_compose_with_native_species_scope() {
    let nonce = rand::random::<u128>();
    let named = CatalogPath(
        std::env::temp_dir().join(format!("query-expression-named-{nonce:032x}.sqlite")),
    );
    let sidecar = CatalogPath(
        std::env::temp_dir().join(format!("query-expression-sidecar-{nonce:032x}.sqlite")),
    );
    catalog(&named.0);
    expression_catalog(&sidecar.0);
    let db = Connection::open(&named.0).unwrap();
    db.execute_batch(
        "INSERT INTO metadata VALUES ('species_filter_sha256','fixture');
         UPDATE records SET species='Ecol' WHERE id='FBal0000308';",
    )
    .unwrap();
    drop(db);
    let mut cfg = test_config();
    cfg.query_records_path = Some(named.0.clone());
    cfg.query_expression_path = Some(sidecar.0.clone());
    let client = client_at(&start(cfg)).await;

    let context = || {
        condition(
            "expression_context",
            "expression_matches",
            json!({"stage":"FBdv:00005336","anatomy":"FBbt:00003624"}),
        )
    };
    let genes = call(
        &client,
        "query_records",
        json!({
            "data_class":"gene", "clauses":[context()],
        }),
    )
    .await;
    assert_eq!(genes["ids"], json!(["FBgn0004647"]));
    assert_eq!(genes["species_scope"], "expression_membership");

    let options = call(
        &client,
        "query_records",
        json!({"data_class":"construct","list_options":true}),
    )
    .await;
    let options = &options["options"][0];
    assert!(
        options["expression_species"]
            .as_array()
            .unwrap()
            .contains(&json!("Dmel"))
    );
    let expression_field = options["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["field"] == "expression_context")
        .unwrap();
    assert_eq!(expression_field["operators"], json!(["expression_matches"]));
    assert_eq!(expression_field["dictionary"], false);
    for (species, ids, scope) in [
        ("Dmel", json!(["FBtp0000078"]), "construct_exempt"),
        ("Aech", json!([]), "no_release_index"),
    ] {
        let constructs = call(
            &client,
            "query_records",
            json!({
                "data_class":"construct", "species":species, "clauses":[context()],
            }),
        )
        .await;
        assert_eq!(constructs["ids"], ids);
        assert_eq!(constructs["species_scope"], scope);
    }

    let separated = call(&client,"query_records",json!({
        "data_class":"gene","within_ids":["FBgn0000055"],
        "clauses":[
            condition("expression_context","expression_matches",json!({"stage":"FBdv:00005336"})),
            {"join":"and","field":"expression_context","predicate":{"operator":"expression_matches","value":{"anatomy":"FBbt:00003624"}}},
        ],
    })).await;
    assert_eq!(separated["ids"], json!(["FBgn0000055"]));
    let joint = call(
        &client,
        "query_records",
        json!({
            "data_class":"gene","within_ids":["FBgn0000055"],"clauses":[context()],
        }),
    )
    .await;
    assert_eq!(joint["total"], 0);

    let mut alleles = json!({
        "data_class":"allele","species":"Dmel","limit":1,
        "within_ids":["fbal0000308","FBal0000332","FBal0000333"],
        "clauses":[
            context(),
            {"join":"or","field":"id","predicate":{"operator":"equals","value":"FBal0000332"}},
            {"join":"but_not","field":"id","predicate":{"operator":"equals","value":"FBal0000308"}},
        ],
    });
    let first = call(&client, "query_records", alleles.clone()).await;
    assert_eq!(first["species_scope"], "expression_membership");
    assert_eq!(first["total"], 2);
    assert_eq!(first["ids"], json!(["FBal0000308"]));
    alleles["offset"] = first["next_offset"].clone();
    let second = call(&client, "query_records", alleles.clone()).await;
    assert_eq!(second["ids"], json!(["FBal0000332"]));
    assert!(second["next_offset"].is_null());
    alleles["species"] = json!("Aech");
    let unavailable = call(&client, "query_records", alleles).await;
    assert_eq!(unavailable["total"], 0);
    assert_eq!(unavailable["species_scope"], "no_release_index");

    let assay = call(&client,"query_records",json!({
        "data_class":"gene","clauses":[condition("expression_context","expression_matches",json!({"assay":"MI:0494"}))],
    })).await;
    assert_eq!(assay["ids"], json!(["FBgn0000055"]));
    for value in [
        json!({}),
        json!({"anatomy":"GO:0005737"}),
        json!({"assay":"in situ"}),
        json!({"assay":" MI:0494 "}),
    ] {
        let malformed = call_raw(&client,"query_records",json!({
            "data_class":"gene","clauses":[condition("expression_context","expression_matches",value)],
        })).await.unwrap();
        assert_eq!(malformed.is_error, Some(true));
        assert_eq!(
            malformed.structured_content.unwrap()["error"],
            "invalid_input"
        );
    }
}

#[tokio::test]
async fn expression_catalog_rejects_hits_without_indexed_terms() {
    let nonce = rand::random::<u128>();
    let named = CatalogPath(
        std::env::temp_dir().join(format!("query-expression-named-{nonce:032x}.sqlite")),
    );
    let sidecar = CatalogPath(
        std::env::temp_dir().join(format!("query-expression-orphan-{nonce:032x}.sqlite")),
    );
    catalog(&named.0);
    expression_catalog(&sidecar.0);
    Connection::open(&named.0)
        .unwrap()
        .execute(
            "INSERT INTO metadata VALUES ('species_filter_sha256','fixture')",
            [],
        )
        .unwrap();
    Connection::open(&sidecar.0)
        .unwrap()
        .execute("UPDATE hits SET statement=4 WHERE id='FBal0000308'", [])
        .unwrap();
    support::server::ensure_db();
    let mut cfg = test_config();
    cfg.query_records_path = Some(named.0.clone());
    cfg.query_expression_path = Some(sidecar.0.clone());
    let chado = flybase_mcp::backends::chado::Chado::connect(&cfg)
        .await
        .unwrap();
    let error = flybase_mcp::server::app(&cfg, chado).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expression hit without indexed statement terms"),
        "{error:#}"
    );

    cfg.query_expression_path = None;
    let client = client_at(&start(cfg)).await;
    let options = call(
        &client,
        "query_records",
        json!({"data_class":"gene","list_options":true}),
    )
    .await;
    assert!(options["options"][0].get("expression_species").is_none());
    for (request, expected) in [
        (
            json!({"data_class":"gene","clauses":[condition("expression_context",
            "expression_matches", json!({"assay":"MI:0494"}))]}),
            "backend_unavailable",
        ),
        (
            json!({"data_class":"gene","dictionary":"expression_context"}),
            "invalid_input",
        ),
    ] {
        let reply = call_raw(&client, "query_records", request).await.unwrap();
        assert_eq!(reply.is_error, Some(true));
        assert_eq!(reply.structured_content.unwrap()["error"], expected);
    }
}

#[tokio::test]
async fn structural_catalogs_keep_linked_and_primary_ids_in_scope() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-structural-records-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;

    let balancers = call(
        &client,
        "query_records",
        json!({"data_class": "balancer", "clauses": [
            condition("parent_aberration", "related_id", json!("FBab0005463")),
            {"join": "but_not", "field": "insertions", "predicate": {"operator": "is_not_null"}},
        ]}),
    )
    .await;
    assert_eq!(balancers["ids"], json!(["FBba0000051"]));

    let features = call(
        &client,
        "query_records",
        json!({"data_class": "sequence_feature", "clauses": [
            condition("id", "equals", json!("fbsf0000001963")),
            {"join": "and", "field": "sequence_length", "predicate": {"operator": "between", "min": 296, "max": 297}},
        ]}),
    )
    .await;
    assert_eq!(features["ids"], json!(["FBsf0000001963"]));
}

#[tokio::test]
async fn sequence_feature_links_respect_the_selected_species_scope() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-sequence-features-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let mut args = json!({
        "data_class": "sequence_feature",
        "species": "Dmel",
        "clauses": [condition("associated_gene", "related_id", json!("FBgn0012037"))],
        "limit": 1,
    });
    let selected = call(&client, "query_records", args.clone()).await;
    assert_eq!(selected["total"], 1);
    assert_eq!(selected["ids"], json!(["FBsf0000159861"]));

    args["species"] = json!("all");
    let all_species = call(&client, "query_records", args.clone()).await;
    assert_eq!(all_species["total"], 2);
    assert_eq!(all_species["ids"], json!(["FBsf0000118447"]));
    args["offset"] = all_species["next_offset"].clone();
    let next = call(&client, "query_records", args).await;
    assert_eq!(next["ids"], json!(["FBsf0000159861"]));
    assert!(next["next_offset"].is_null());
}

#[tokio::test]
async fn selected_ids_bound_all_clauses_and_preserve_the_species_scope() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-selected-records-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;

    let mut args = json!({
        "data_class": "gene",
        "within_ids": ["FBgn0004647", "fbGN0000055", "FBgn0000055", "FBgn9999999"],
        "limit": 1,
    });
    let first = call(&client, "query_records", args.clone()).await;
    assert_eq!(first["species"], "all");
    assert_eq!(first["total"], 2);
    assert_eq!(first["ids"], json!(["FBgn0000055"]));
    args["offset"] = first["next_offset"].clone();
    let second = call(&client, "query_records", args.clone()).await;
    assert_eq!(second["ids"], json!(["FBgn0004647"]));
    assert!(second["next_offset"].is_null());

    args["offset"] = json!(0);
    args["clauses"] = json!([
        condition("symbol", "equals", json!("Adh")),
        {"join": "or", "field": "symbol", "predicate": {"operator": "equals", "value": "ms(1)S21"}},
        {"join": "but_not", "field": "symbol", "predicate": {"operator": "equals", "value": "N"}},
    ]);
    let refined = call(&client, "query_records", args).await;
    assert_eq!(refined["total"], 1);
    assert_eq!(refined["ids"], json!(["FBgn0000055"]));

    let args = json!({
        "data_class": "gene",
        "within_ids": ["FBgn0004647", "FBgn0000055"],
        "clauses": [
            condition("id", "equals", json!("FBgn0000055")),
            {"join": "and", "field": "name_synonyms", "predicate": {"operator": "phrase", "value": "First alias"}},
        ],
    });
    let pinned = call(&client, "query_records", args).await;
    assert_eq!(pinned["ids"], json!(["FBgn0000055"]));

    let mut args = json!({"data_class": "transcript", "within_ids": ["FBtr0089686"]});
    let all = call(&client, "query_records", args.clone()).await;
    assert_eq!(all["ids"], json!(["FBtr0089686"]));
    args["species"] = json!("Dmel");
    let dmel = call(&client, "query_records", args).await;
    assert_eq!(dmel["total"], 0);
}

#[tokio::test]
async fn selected_ids_validate_transport_conflicts_and_website_input_limit() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-selected-record-limits-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let inputs = [
        json!({"data_class": "gene", "within_ids": []}),
        json!({"data_class": "gene", "within_ids": ["FBal0000332"]}),
        json!({"data_class": "gene", "within_ids": ["Adh"]}),
        json!({"data_class": "gene", "within_ids": ["FBgn0000055"], "list_options": true}),
        json!({"data_class": "gene", "within_ids": ["FBgn0000055"], "dictionary": "symbol"}),
    ];
    for args in inputs {
        let result = call_raw(&client, "query_records", args).await.unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(result.structured_content.unwrap()["error"], "invalid_input");
    }

    let mut ids: Vec<_> = (9_970_001..9_980_000)
        .map(|id| format!("FBgn{id}"))
        .collect();
    ids.push("FBgn0000055".to_owned());
    assert_eq!(ids.len(), 10_000);
    let at_limit = call(
        &client,
        "query_records",
        json!({"data_class": "gene", "within_ids": ids}),
    )
    .await;
    assert_eq!(at_limit["ids"], json!(["FBgn0000055"]));
    ids.push("FBgn0000055".to_owned());
    let over_limit = call_raw(
        &client,
        "query_records",
        json!({"data_class": "gene", "within_ids": ids}),
    )
    .await
    .unwrap();
    assert_eq!(over_limit.is_error, Some(true));
    assert_eq!(
        over_limit.structured_content.unwrap()["error"],
        "invalid_input"
    );
}

#[tokio::test]
async fn named_queries_apply_the_website_species_membership() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-species-records-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let mut input = json!({
        "data_class": "transcript",
        "clauses": [condition("id", "equals", json!("FBtr0089686"))],
    });
    let default_species = call(&client, "query_records", input.clone()).await;
    assert_eq!(default_species["total"], 0);

    input["species"] = json!("all");
    let all_species = call(&client, "query_records", input).await;
    assert_eq!(all_species["ids"], json!(["FBtr0089686"]));
}

#[tokio::test]
async fn named_queries_run_and_page_through_the_mcp_tool() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-records-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let options = call(&client, "query_records", json!({"list_options": true})).await;
    assert_eq!(options["options"][0]["data_class"], "gene");
    assert_eq!(options["options"][0]["species"], json!(["Dmel", "Dsim"]));

    let mut args = json!({
        "data_class": "allele",
        "limit": 1,
        "clauses": [
            condition("associated_gene", "equals", json!("Adh")),
            {"field": "mutagen", "predicate": {"operator": "equals", "value": "spontaneous"}, "join": "but_not"}
        ]
    });
    let page = call(&client, "query_records", args.clone()).await;
    assert_eq!(page["total"], 2);
    assert_eq!(page["ids"], json!(["FBal0000332"]));
    assert_eq!(page["next_offset"], 1);
    args["offset"] = json!(1);
    let next = call(&client, "query_records", args.clone()).await;
    assert_eq!(next["ids"], json!(["FBal0000333"]));
    assert_eq!(next["has_more"], false);
    args["offset"] = json!(100);
    let beyond = call(&client, "query_records", args).await;
    assert_eq!(beyond["total"], 2);
    assert_eq!(beyond["ids"], json!([]));

    let left_to_right = call(
        &client, "query_records",
        json!({"data_class": "gene", "clauses": [
            condition("name", "phrase", json!("alcohol dehydrogenase")),
            {"field": "symbol", "predicate": {"operator": "equals", "value": "n"}, "join": "or"},
            {"field": "location_min", "predicate": {"operator": "between", "min": 3134870, "max": 3134870}, "join": "and"},
        ]}),
    ).await;
    assert_eq!(left_to_right["ids"], json!(["FBgn0004647"]));

    let dictionary = call(
        &client,
        "query_records",
        json!({
            "data_class": "allele", "dictionary": "mutagen", "limit": 1, "offset": 1,
        }),
    )
    .await;
    assert_eq!(dictionary["total"], 2);
    assert_eq!(dictionary["source_total"], 3);
    assert_eq!(dictionary["dictionary_is_sampled"], true);
    assert_eq!(
        dictionary["values"],
        json!([{"value": "spontaneous", "occurrences": 1}])
    );

    let result = call(&client, "query_records", json!({
        "data_class": "gene", "clauses": [
            condition("id", "equals", json!("fbgn0024618")),
            {"join": "and", "field": "name", "predicate": {"operator": "phrase", "value": "(1)"}}
        ]
    })).await;
    assert_eq!(result["total"], 0);
    let result = call(
        &client,
        "query_records",
        json!({
            "data_class": "gene", "clauses": [condition("name", "phrase", json!("ms(1)S21"))]
        }),
    )
    .await;
    assert_eq!(result["ids"], json!(["FBgn0024618"]));

    for (operator, expected) in [("equals", json!([])), ("phrase", json!(["FBal0003776"]))] {
        let result = call(
            &client,
            "query_records",
            json!({
                "data_class": "allele", "clauses": [condition("mutagen", operator, json!("3H"))]
            }),
        )
        .await;
        assert_eq!(result["ids"], expected);
    }
    let exact = call(&client, "query_records", json!({
        "data_class": "allele", "clauses": [condition("mutagen", "equals", json!("spontaneous"))]
    })).await;
    assert_eq!(exact["ids"], json!(["FBal0000308", "FBal0003776"]));

    let alias = call(&client, "query_records", json!({
        "data_class": "gene", "clauses": [condition("name_synonyms", "equals", json!("Second alias"))]
    })).await;
    assert_eq!(alias["ids"], json!(["FBgn0000055"]));
    let related = call(
        &client,
        "query_records",
        json!({
            "data_class": "transcript", "limit": 1, "clauses": [
                condition("associated_gene", "related_id", json!("FBgn0031081")),
            ]
        }),
    )
    .await;
    assert_eq!(related["ids"], json!(["FBtr0070000"]));
    assert_eq!(related["total"], 2);
    assert_eq!(related["next_offset"], 1);
    let narrowed = call(&client, "query_records", json!({
        "data_class": "transcript", "clauses": [
            condition("associated_gene", "related_id", json!("FBgn0031081")),
            {"join": "and", "field": "length", "predicate": {"operator": "greater_than", "value": 3200}}
        ]
    })).await;
    assert_eq!(narrowed["ids"], json!(["FBtr0070000"]));
    let decimal = call(&client, "query_records", json!({
        "data_class": "polypeptide", "clauses": [
            {"field": "predicted_mw", "predicate": {"operator": "between", "min": 89, "max": 90}}
        ]
    })).await;
    assert_eq!(decimal["ids"], json!(["FBpp0070000"]));

    for (selector, expected) in [
        ("antibody_information", "without a supported"),
        ("unknown_field", "unknown"),
    ] {
        let result = call_raw(
            &client,
            "query_records",
            json!({
                "data_class": "gene", "clauses": [condition(selector, "equals", json!("value"))]
            }),
        )
        .await
        .unwrap();
        let body = result.structured_content.unwrap();
        assert_eq!(body["error"], "invalid_input");
        assert!(
            body["message"].as_str().unwrap().contains(expected),
            "{body}"
        );
    }

    for payload in [
        json!({"data_class": "gene", "clauses": [condition("location_min", "equals", json!("3134870"))]}),
        json!({"data_class": "gene", "clauses": [condition("mutagen", "equals", json!("spontaneous"))]}),
        json!({"data_class": "gene", "clauses": [condition("symbol", "equals", json!("N")), condition("symbol", "equals", json!("w"))]}),
    ] {
        let result = call_raw(&client, "query_records", payload).await.unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(result.structured_content.unwrap()["error"], "invalid_input");
    }
}

#[tokio::test]
async fn references_search_identifiers_and_page_across_indexed_species() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-reference-records-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;

    let options = call(
        &client,
        "query_records",
        json!({"data_class": "reference", "list_options": true}),
    )
    .await;
    let species = options["options"][0]["species"].as_array().unwrap();
    assert_eq!(species.len(), 77);
    assert_eq!(species[0], "all");
    assert_eq!(options["options"][0]["species_scope"]["all"], "all_records");

    let mut input = json!({
        "data_class": "reference",
        "clauses": [condition("doi", "equals", json!("10.1073/PNAS.77.12.7362"))],
    });
    for (species, total, scope) in [
        ("Dmel", 1, "reference_exempt"),
        ("Dsim", 1, "reference_exempt"),
        ("all", 1, "all_records"),
        ("Aech", 0, "no_release_index"),
    ] {
        input["species"] = json!(species);
        let result = call(&client, "query_records", input.clone()).await;
        assert_eq!(result["total"], total);
        assert_eq!(result["species_scope"], scope);
        if total == 1 {
            assert_eq!(result["ids"], json!(["FBrf0035550"]));
        }
    }

    let selected_reference = call(
        &client,
        "query_records",
        json!({
            "data_class": "reference", "species": "Dsim",
            "within_ids": ["FBrf0036286", "fbrf0035550", "FBrf9999999"],
            "clauses": [condition("pubmed_id", "equals", json!("6784121"))],
        }),
    )
    .await;
    assert_eq!(selected_reference["ids"], json!(["FBrf0035550"]));
    assert_eq!(selected_reference["species_scope"], "reference_exempt");

    let mut pages = json!({
        "data_class": "reference",
        "limit": 1,
        "clauses": [
            condition("authors", "phrase", json!("Muskavitch")),
            {"join": "and", "field": "year", "predicate": {"operator": "between", "min": 1980, "max": 1981}},
        ],
    });
    let first = call(&client, "query_records", pages.clone()).await;
    assert_eq!(first["total"], 2);
    assert_eq!(first["ids"], json!(["FBrf0035550"]));
    pages["offset"] = first["next_offset"].clone();
    let second = call(&client, "query_records", pages).await;
    assert_eq!(second["ids"], json!(["FBrf0036286"]));
    assert_eq!(second["has_more"], false);
}

#[tokio::test]
async fn stock_scope_distinguishes_membership_from_the_organism_field() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-stock-records-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let options = call(
        &client,
        "query_records",
        json!({"data_class": "stock", "list_options": true}),
    )
    .await;
    assert_eq!(options["default_species"], "Dmel");
    let species = options["options"][0]["species"].as_array().unwrap();
    assert_eq!(species.len(), 77);
    assert_eq!(species[0], "all");
    assert_eq!(options["options"][0]["species_scope"]["all"], "all_records");
    assert_eq!(
        options["options"][0]["species_scope"]["Dmel"],
        "no_class_members"
    );
    assert_eq!(
        options["options"][0]["species_scope"]["Pbar"],
        "no_release_index"
    );

    let mut input = json!({
        "data_class": "stock",
        "clauses": [
            condition("stock_number", "equals", json!("13000-0081.00")),
            {"join": "and", "field": "species_abbreviation", "predicate": {"operator": "equals", "value": "Dbus"}},
        ],
    });
    let default = call(&client, "query_records", input.clone()).await;
    assert_eq!(default["species"], "Dmel");
    assert_eq!(default["species_scope"], "no_class_members");
    assert_eq!(default["total"], 0);

    input["species"] = json!("Dbus");
    let named = call(&client, "query_records", input.clone()).await;
    assert_eq!(named["species_scope"], "no_class_members");
    assert_eq!(named["ids"], json!([]));

    input["species"] = json!("all");
    let found = call(&client, "query_records", input.clone()).await;
    assert_eq!(found["species_scope"], "all_records");
    assert_eq!(found["ids"], json!(["FBst0200009"]));
    input["clauses"][0]["predicate"]["value"] = json!("13000-0081");
    let no_match = call(&client, "query_records", input.clone()).await;
    assert_eq!(no_match["species_scope"], "all_records");
    assert_eq!(no_match["total"], 0);

    let mut within = json!({
        "data_class": "stock", "within_ids": ["FBst0000002", "FBst0200009", "fbst0200009"],
        "clauses": [condition("species_abbreviation", "equals", json!("Dbus"))],
    });
    let reduced = call(&client, "query_records", within.clone()).await;
    assert_eq!(reduced["species_scope"], "all_records");
    assert_eq!(reduced["ids"], json!(["FBst0200009"]));
    within["species"] = json!("Dbus");
    let absent = call(&client, "query_records", within.clone()).await;
    assert_eq!(absent["species_scope"], "no_class_members");
    assert_eq!(absent["total"], 0);

    for (species, field, message) in [
        (
            "Unlisted",
            "stock_number",
            "use a species from list_options",
        ),
        ("Dmel", "email", "without a supported"),
        ("Pbar", "unknown_field", "unknown"),
    ] {
        let result = call_raw(
            &client,
            "query_records",
            json!({"data_class": "stock", "species": species,
                "clauses": [condition(field, "equals", json!("13000-0081.00"))]}),
        )
        .await
        .unwrap();
        let body = result.structured_content.unwrap();
        assert_eq!(body["error"], "invalid_input");
        assert!(
            body["message"].as_str().unwrap().contains(message),
            "{body}"
        );
    }
}

#[tokio::test]
async fn clone_accessions_links_and_scope_use_the_indexed_organism() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-clone-records-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let mut accession = json!({
        "data_class": "clone",
        "clauses": [
            condition("five_prime_insert_sequence_genbank", "equals", json!("aa012345.1")),
            {"join": "and", "field": "library", "predicate": {"operator": "related_id", "value": "FBlc0000001"}},
        ],
    });
    let found = call(&client, "query_records", accession.clone()).await;
    assert_eq!(found["ids"], json!(["FBcl0296897"]));
    assert_eq!(found["species_scope"], "release_membership");
    accession["clauses"][0]["predicate"]["value"] = json!("AA012345");
    let incomplete = call(&client, "query_records", accession).await;
    assert_eq!(incomplete["total"], 0);

    for (data_class, value, id) in [
        ("clone", "Second synonym", "FBcl0296897"),
        ("library", "Alternate library alias", "FBlc0000001"),
    ] {
        let result = call(
            &client,
            "query_records",
            json!({
                "data_class":data_class, "species":"all",
                "clauses":[condition("symbol_synonyms", "equals", json!(value))],
            }),
        )
        .await;
        assert_eq!(result["ids"], json!([id]));
    }

    let mut ids = json!({"data_class": "clone", "within_ids": ["FBcl0702888", "FBcl0296897"]});
    let all = call(&client, "query_records", ids.clone()).await;
    assert_eq!(all["ids"], json!(["FBcl0296897", "FBcl0702888"]));
    for (species, expected, scope) in [
        ("Dpse", json!(["FBcl0702888"]), "release_membership"),
        ("Dsim", json!([]), "no_class_members"),
        ("Aech", json!([]), "no_release_index"),
    ] {
        ids["species"] = json!(species);
        let result = call(&client, "query_records", ids.clone()).await;
        assert_eq!(result["ids"], expected);
        assert_eq!(result["species_scope"], scope);
    }
}

#[tokio::test]
async fn library_counts_use_literal_text_and_organism_is_separate_from_global_filter() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-library-records-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let mut payload = json!({
        "data_class": "library",
        "clauses": [
            condition("number_in_collection", "equals", json!("142200000")),
            {"join": "and", "field": "species_abbreviation", "predicate": {"operator": "equals", "value": "Dmel"}},
        ],
    });
    let scoped = call(&client, "query_records", payload.clone()).await;
    assert_eq!(scoped["species_scope"], "no_class_members");
    assert_eq!(scoped["total"], 0);

    payload["species"] = json!("all");
    let data = call(&client, "query_records", payload).await;
    assert_eq!(data["ids"], json!(["FBlc0000029"]));
    assert_eq!(data["species_scope"], "all_records");

    let invalid = call_raw(
        &client,
        "query_records",
        json!({
            "data_class": "library", "species": "Dmel",
            "clauses": [condition("number_in_collection", "greater_than", json!(142200000))],
        }),
    )
    .await
    .unwrap();
    assert_eq!(invalid.is_error, Some(true));
    assert!(
        invalid.structured_content.unwrap()["message"]
            .as_str()
            .unwrap()
            .contains("does not support")
    );
}

#[tokio::test]
async fn constructs_preserve_mixed_ids_and_website_species_scope() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-construct-records-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let related = condition("segments", "related_id", json!("FBms0000232"));
    let native_scope = call(
        &client,
        "query_records",
        json!({"data_class": "construct", "clauses": [related.clone()]}),
    )
    .await;
    assert_eq!(native_scope["ids"], json!(["FBmc0002959", "FBtp0000078"]));
    assert_eq!(native_scope["species"], "Dmel");
    assert_eq!(native_scope["species_scope"], "construct_exempt");

    let mut exact_id = json!({
        "data_class": "construct",
        "clauses": [
            condition("id", "equals", json!("fbmc0002959")),
            {"join":"and", "field":"segments", "predicate":{"operator":"related_id", "value":"FBms0000232"}},
        ],
    });
    let folded = call(&client, "query_records", exact_id.clone()).await;
    assert_eq!(folded["ids"], json!(["FBmc0002959"]));
    exact_id["clauses"][0]["predicate"]["case_sensitive"] = json!(true);
    let case_sensitive = call(&client, "query_records", exact_id).await;
    assert_eq!(case_sensitive["total"], 0);

    let mut payload = json!({
        "data_class": "construct", "limit": 1,
        "within_ids": ["FBtp0000078", "FBms0000232", "fbmc0002959", "FBtp0000078", "FBmc9999999"],
        "clauses": [
            related,
            {"join":"or", "field":"species_abbreviation", "predicate":{"operator":"equals", "value":"Dmel"}},
            {"join":"but_not", "field":"has_image", "predicate":{"operator":"equals", "value":"yes"}},
        ],
    });
    let first = call(&client, "query_records", payload.clone()).await;
    assert_eq!(first["total"], 2);
    assert_eq!(first["ids"], json!(["FBmc0002959"]));
    assert_eq!(first["species_scope"], "all_records");
    payload["offset"] = first["next_offset"].clone();
    let second = call(&client, "query_records", payload.clone()).await;
    assert_eq!(second["ids"], json!(["FBms0000232"]));
    assert!(second["next_offset"].is_null());

    payload["species"] = json!("Aech");
    let unsupported_scope = call(&client, "query_records", payload).await;
    assert_eq!(unsupported_scope["total"], 0);
    assert_eq!(unsupported_scope["species_scope"], "no_release_index");

    let malformed = call_raw(
        &client,
        "query_records",
        json!({"data_class":"construct", "within_ids":["FBgn0004647"]}),
    )
    .await
    .unwrap();
    assert_eq!(malformed.is_error, Some(true));
}

#[tokio::test]
async fn query_records_reports_missing_catalog() {
    let client = client().await;
    let result = call_raw(&client, "query_records", json!({"list_options": true}))
        .await
        .unwrap();
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        result.structured_content.unwrap()["error"],
        "backend_unavailable"
    );
}

#[tokio::test]
async fn incomplete_query_dictionary_prevents_startup() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-records-missing-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let writer = Connection::open(&path.0).unwrap();
    writer
        .execute(
            "DELETE FROM dictionary_catalog WHERE data_class='gene' AND field='feature_type'",
            [],
        )
        .unwrap();
    drop(writer);

    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let chado = flybase_mcp::backends::chado::Chado::connect(&cfg)
        .await
        .unwrap();
    let error = flybase_mcp::server::app(&cfg, chado).expect_err("incomplete dictionary refused");
    assert!(error.to_string().contains("dictionary"), "{error}");
}

#[tokio::test]
async fn query_templates_browse_and_retrieve_without_a_query_index() {
    let mut cfg = test_config();
    cfg.release = "FB2026_03".into();
    let client = client_at(&start(cfg)).await;
    let browse = json!({"templates":{"action":"list","target":"FBST","keywords":["Stock Collection","Bloomington"]},"limit":1});
    let page = call(&client, "query_records", browse).await;
    assert_eq!(page["target"], "fbst");
    assert_eq!(page["returned"], 1);
    assert_eq!(page["templates"][0]["id"], "20.template");
    assert!(
        page["all_keywords"].as_array().unwrap().len()
            >= page["available_keywords"].as_array().unwrap().len()
    );
    let data = call(
        &client,
        "query_records",
        json!({"templates":{"action":"get","id":"20.template"}}),
    )
    .await;
    let raw = data["query_text"].as_str().unwrap();
    assert!(raw.contains("target=fbal") && raw.contains("target=fbst"));
    assert_eq!(data["target"], "fbst");
    let empty = call(
        &client,
        "query_records",
        json!({"templates":{"action":"list","target":"fbsf"}}),
    )
    .await;
    assert_eq!(empty["total"], 0);
    for args in [
        json!({"templates":{"action":"get","id":"../20.template"}}),
        json!({"templates":{"action":"get","id":"20.template"},"limit":3}),
        json!({"templates":{"action":"list"},"data_class":"gene"}),
    ] {
        let error = call_raw(&client, "query_records", args).await.unwrap();
        assert_eq!(error.structured_content.unwrap()["error"], "invalid_input");
    }
}

#[tokio::test]
async fn query_templates_require_matching_release() {
    let result = call_raw(
        &client().await,
        "query_records",
        json!({"templates":{"action":"list"}}),
    )
    .await
    .unwrap();
    assert_eq!(
        result.structured_content.unwrap()["error"],
        "backend_unavailable"
    );
}

#[tokio::test]
async fn portable_query_files_reopen_edit_and_save_through_the_tool() {
    let client = client().await;
    let blank = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"save","document":{"lines":[{"kind":"blank"}]}}}),
    )
    .await;
    assert_eq!(blank["query_text"], "\n");
    let unknown = call_raw(&client, "query_records", json!({"saved_query":{"action":"save","document":{"lines":[{"kind":"blank","text":"keep me"}]}}})).await;
    assert!(unknown.is_err() || unknown.unwrap().is_error == Some(true));
    let open = json!({"saved_query":{"action":"open","query_text":"# note\r\ntarget=fbrf\rAND\tfbrf\tfbrf-YEAR\tYear\t2006\tno"}});
    let original = call(&client, "query_records", open).await;
    assert_eq!(
        original["query_text"],
        "# note\ntarget=fbrf\nAND\tfbrf\tfbrf-YEAR\tYear\t2006\tno\n"
    );
    let mut doc = original["document"].clone();
    doc["lines"][2]["value"] = json!("2007");
    let saved = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"save","document":doc}}),
    )
    .await;
    assert!(
        saved["query_text"]
            .as_str()
            .unwrap()
            .contains("Year\t2007\tno\n")
    );
    let reopened = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"open","query_text":saved["query_text"]}}),
    )
    .await;
    assert_eq!(doc, reopened["document"]);
    let new = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"new"}}),
    )
    .await;
    assert_eq!(
        new["query_text"],
        "target=fbgn\noutput=HitList\nformat=-\nspecies=Dmel\nguistyle=1\n"
    );
    for args in [
        json!({"saved_query":{"action":"open","query_text":"AND\tupload\tlocal\tIDs\tids_from_file\tno"}}),
        json!({"saved_query":{"action":"save","document":{"lines":[{"kind":"comment","text":"old\ntarget=fbrf"}]}}}),
        json!({"saved_query":{"action":"open","query_text":"x".repeat(16385)}}),
        json!({"saved_query":{"action":"new"},"templates":{"action":"list"}}),
        json!({"saved_query":{"action":"new"},"limit":1}),
    ] {
        let r = call_raw(&client, "query_records", args).await.unwrap();
        assert_eq!(r.structured_content.unwrap()["error"], "invalid_input");
    }
}

#[tokio::test]
async fn execute_saved_queries_with_paging_and_selected_ids() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-saved-run-{:032x}.sqlite",
        rand::random::<u128>()
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let constructs = "target=fbtp\nspecies=all\nAND\tfbtp\tfbtp-FBID_KEY\tID\tFBms0000232\tno\nOR\tfbtp\tfbtp-FBID_KEY\tID\tFBtp0000078\tno\nOR\tfbtp\tfbtp-FBID_KEY\tID\tFBmc0002959\tno";
    let selected = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"run","query_text":constructs}}),
    )
    .await;
    assert_eq!(
        selected["ids"],
        json!(["FBmc0002959", "FBms0000232", "FBtp0000078"])
    );
    let years = "target=fbrf\nspecies=all\nAND\tfbrf\tfbrf-YEAR\tYear\t1980 .. 1981\tyes\n";
    let first = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"run","query_text":years},"limit":1}),
    )
    .await;
    assert_eq!(first["total"], 2);
    assert_eq!(first["ids"], json!(["FBrf0035550"]));
    assert_eq!(first["next_offset"], 1);
    let second = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"run","query_text":years},"limit":1,"offset":1}),
    )
    .await;
    assert_eq!(second["ids"], json!(["FBrf0036286"]));
    let selection = call(
        &client,
        "query_records",
        json!({
            "saved_query": {"action":"run", "query_text":years},
            "within_ids": ["FBrf0036286","FBrf0036286"]
        }),
    )
    .await;
    assert_eq!(selection["ids"], second["ids"]);
    let foreign_id = "FBgn0130000";
    let foreign_clause = "AND\tfbgn\tfbgn-FBID_KEY\tID\tFBgn0130000\tno";
    for (species, expected) in [("", json!([])), ("species=all\n", json!([foreign_id]))] {
        let text = format!("target=fbgn\n{species}{foreign_clause}\n");
        let result = call(
            &client,
            "query_records",
            json!({
                "saved_query": {"action":"run", "query_text":text},
                "within_ids": [foreign_id]
            }),
        )
        .await;
        assert_eq!(result["ids"], expected);
    }
    let file = "target=fbgn\n-\t-\t-\t-\t-\tno\nAND\tfbgn\tfbgn-SYMBOL\tGene\tAdh\tno\nOR\tfbgn\tfbgn-SYMBOL\tGene\tN\tno\nBUT NOT\tfbgn\tfbgn-FBID_KEY\tID\tFBgn0000055\tno\n";
    let result = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"run","query_text":file}}),
    )
    .await;
    assert_eq!(result["ids"], json!(["FBgn0004647"]));
    for (condition, expected) in [
        ("IS NULL", json!(["FBrf0036286"])),
        ("IS NOT NULL", json!(["FBrf0035550"])),
    ] {
        let text = format!("target=fbrf\nAND\tfbrf\tfbrf-DOI\tDOI\t{condition}\tno");
        let result = call(
            &client,
            "query_records",
            json!({"saved_query":{"action":"run","query_text":text}}),
        )
        .await;
        assert_eq!(result["ids"], expected);
    }
    for text in [
        "target=fbgn\nBUT NOT\tfbgn\tfbgn-SYMBOL\tGene\tAdh\tno",
        "target=fbgn\n-\t-\t-\t-\t-\tno\nOR\tfbgn\tfbgn-SYMBOL\tGene\tAdh\tno",
        "target=fbgn\nspecies=\nAND\tfbgn\tfbgn-SYMBOL\tGene\tAdh\tno",
        "target=fbgn\nAND\tfbpp\tfbpp-LENGTH\tLength\t>10\tno",
        "target=fbgn\nAND\tfbgn\tfbgn-SYMBOL\tGene\tAd*\tno",
        "target=fbrf\nAND\tfbrf\tfbrf-YEAR\tYear\t1980.2\tno",
        "target=fbal\nAND\tfbal\tfbal-ASSOCIATED_GENE\tGene\tFBgn0000055\tno",
        "target=fbrf\ntarget=fbrf\nAND\tfbrf\tfbrf-YEAR\tYear\t1980\tno",
    ] {
        let r = call_raw(
            &client,
            "query_records",
            json!({"saved_query":{"action":"run","query_text":text}}),
        )
        .await
        .unwrap();
        assert_eq!(r.structured_content.unwrap()["error"], "invalid_input");
    }
}

fn install_go_fixture(path: &std::path::Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "CREATE TABLE go_genes(term TEXT NOT NULL,record_id TEXT NOT NULL,PRIMARY KEY(term,record_id));
             CREATE TABLE go_children(parent TEXT NOT NULL,child TEXT NOT NULL,PRIMARY KEY(parent,child));
             INSERT INTO metadata VALUES ('go_query_schema','1'), ('go_gene_pairs','4'), ('go_tree_edges','2');
             INSERT INTO go_genes VALUES
                ('GO:0000001','FBgn0004647'), ('GO:0000002','FBgn0004647'),
                ('GO:0000003','FBgn0000055'), ('GO:0000003','FBgn0130000');
             INSERT INTO go_children VALUES
                ('GO:0000001','GO:0000002'), ('GO:0000002','GO:0000003');",
        )
        .unwrap();
}

#[tokio::test]
async fn native_go_membership_combines_exact_and_subtree_queries() {
    let path = CatalogPath(
        std::env::temp_dir().join(format!("query-go-{:032x}.sqlite", rand::random::<u128>(),)),
    );
    catalog(&path.0);
    install_go_fixture(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let options = call(
        &client,
        "query_records",
        json!({"list_options":true,"data_class":"gene"}),
    )
    .await;
    let field = options["options"][0]["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["field"] == "go_term")
        .unwrap();
    assert_eq!(field["operators"], json!(["ontology_term"]));
    let lookup = |include| {
        json!({"field":"go_term","predicate":{
            "operator":"ontology_term","value":"GO:0000001","include_descendants":include
        }})
    };
    let direct = call(
        &client,
        "query_records",
        json!({"data_class":"gene","clauses":[lookup(false)]}),
    )
    .await;
    assert_eq!(direct["total"], 1);
    assert_eq!(direct["ids"], json!(["FBgn0004647"]));
    let page = call(
        &client,
        "query_records",
        json!({"data_class":"gene","clauses":[lookup(true)],"offset":1,"limit":1}),
    )
    .await;
    assert_eq!(page["total"], 2);
    assert_eq!(page["ids"], json!(["FBgn0004647"]));
    assert_eq!(page["next_offset"], Value::Null);
    let mut exclusion = lookup(false);
    exclusion["join"] = json!("but_not");
    let selected = call(
        &client,
        "query_records",
        json!({"data_class":"gene", "clauses":[lookup(true), exclusion],
               "within_ids":["FBgn0130000","FBgn0000055","FBgn0004647","FBgn0004647"]}),
    )
    .await;
    assert_eq!(selected["total"], 2);
    assert_eq!(selected["ids"], json!(["FBgn0000055", "FBgn0130000"]));
}

#[tokio::test]
async fn website_popup_values_are_independent_of_predicates_and_page_in_native_order() {
    use sha2::{Digest, Sha256};
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-field-values-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    let db = Connection::open(&path.0).unwrap();
    db.execute_batch(include_str!("../data/query_field_values_schema.sql"))
        .unwrap();
    db.execute_batch(
        "INSERT INTO metadata VALUES ('schema','1'),('scope','website-querybuilder-popups'),
           ('release','FB2026_03'),('complete','true'),('menu_count','1'),('choice_count','3');
         INSERT INTO menus VALUES ('fbgn','fbgn-GO_MOLECULAR_FUNCTION',3,6,'fixture');
         INSERT INTO choices VALUES
           ('fbgn','fbgn-GO_MOLECULAR_FUNCTION',0,'Alpha',2),
           ('fbgn','fbgn-GO_MOLECULAR_FUNCTION',1,'alpha',1),
           ('fbgn','fbgn-GO_MOLECULAR_FUNCTION',2,'β-binding',4);",
    )
    .unwrap();
    let hash = format!(
        "{:x}",
        Sha256::digest(include_bytes!("../data/query_field_catalog.json"))
    );
    db.execute(
        "INSERT INTO metadata VALUES ('field_catalog_sha256',?)",
        [hash],
    )
    .unwrap();
    drop(db);
    let mut cfg = test_config();
    cfg.release = "FB2026_03".into();
    cfg.query_field_values_path = Some(path.0.clone());
    let client = client_at(&start(cfg.clone())).await;
    let options = call(
        &client,
        "query_records",
        json!({
            "field_catalog":{"dataset":"fbgn","text":"fbgn-GO_MOLECULAR_FUNCTION"}
        }),
    )
    .await;
    assert_eq!(options["query_index_available"], false);
    assert_eq!(options["fields"][0]["popup_values_available"], true);
    assert!(options["fields"][0]["query_records_selectors"].is_null());
    let mut request =
        json!({"field_values":{"dataset":"FBgn","field":"fbgn-GO_MOLECULAR_FUNCTION"}, "limit":2});
    let first = call(&client, "query_records", request.clone()).await;
    assert_eq!(first["dataset"], "fbgn");
    assert_eq!(first["website_field"], "fbgn-GO_MOLECULAR_FUNCTION");
    assert_eq!(
        first["values"],
        json!([{"value":"Alpha","occurrences":2},{"value":"alpha","occurrences":1}])
    );
    assert_eq!(first["total"], 3);
    assert_eq!(first["source_total"], 6);
    assert_eq!(first["dictionary_is_sampled"], true);
    assert_eq!(first["next_offset"], 2);
    request["offset"] = first["next_offset"].clone();
    let last = call(&client, "query_records", request).await;
    assert_eq!(
        last["values"],
        json!([{"value":"β-binding","occurrences":4}])
    );
    assert!(last["next_offset"].is_null());

    for args in [
        json!({"field_values":{"dataset":"fbgn","field":"fbgn-LOCATION_MIN"}}),
        json!({"field_values":{"dataset":"fbal","field":"fbgn-GO_MOLECULAR_FUNCTION"}}),
        json!({"field_values":{"dataset":"fbgn","field":"fbgn-MISSING"}}),
        json!({"field_values":{"dataset":"expression","field":"expression-id"}}),
        json!({"field_values":{"dataset":"fbgn","field":"fbgn-GO_MOLECULAR_FUNCTION"},"species":"Dmel"}),
        json!({"field_values":{"dataset":"fbgn","field":"fbgn-GO_MOLECULAR_FUNCTION"},"field_catalog":{}}),
    ] {
        let result = call_raw(&client, "query_records", args).await.unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(result.structured_content.unwrap()["error"], "invalid_input");
    }

    cfg.query_field_values_path = None;
    let disabled = client_at(&start(cfg)).await;
    let unavailable = call_raw(
        &disabled,
        "query_records",
        json!({
            "field_values":{"dataset":"fbgn","field":"fbgn-GO_MOLECULAR_FUNCTION"}
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        unavailable.structured_content.unwrap()["error"],
        "backend_unavailable"
    );
}

#[tokio::test]
async fn website_field_catalog_pages_without_a_query_index() {
    let mut cfg = test_config();
    cfg.release = "FB2026_03".into();
    let client = client_at(&start(cfg)).await;
    let page = call(
        &client,
        "query_records",
        json!({"field_catalog":{}, "limit":2, "offset":114}),
    )
    .await;
    assert_eq!(page["total"], 582);
    assert_eq!(page["next_offset"], 116);
    assert_eq!(page["datasets"].as_array().unwrap().len(), 18);
    assert_eq!(page["fields"][0]["dataset"], "fbgn");
    assert_eq!(page["fields"][1]["dataset"], "fbal");
    assert_eq!(page["query_index_available"], false);
    assert!(page["fields"][0]["query_records_selectors"].is_null());
    let upload = call(
        &client,
        "query_records",
        json!({"field_catalog":{"dataset":"upload"}}),
    )
    .await;
    let entry = &upload["fields"][0];
    assert_eq!(entry["session_scoped"], true);
    assert_eq!(entry["name"], "IDs");
    assert!(entry["website_field"].is_null());
    assert!(entry["website_type"].is_null());
    assert_eq!(upload["total"], 1);
    for args in [
        json!({"field_catalog":{"dataset":"unknown"}}),
        json!({"field_catalog":{"text":"a".repeat(129)}}),
        json!({"field_catalog":{"text":format!("{}x", " ".repeat(128))}}),
        json!({"field_catalog":{}, "list_options":true}),
        json!({"field_catalog":{}, "templates":{"action":"list"}}),
        json!({"field_catalog":{}, "saved_query":{"action":"new"}}),
    ] {
        let r = call_raw(&client, "query_records", args).await.unwrap();
        assert_eq!(r.structured_content.unwrap()["error"], "invalid_input");
    }
}

#[tokio::test]
async fn website_field_catalog_links_only_indexed_selectors() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-field-catalog-{:032x}.sqlite",
        rand::random::<u128>()
    )));
    catalog(&path.0);
    install_go_fixture(&path.0);
    let db = rusqlite::Connection::open(&path.0).unwrap();
    db.execute(
        "UPDATE metadata SET value='FB2026_03' WHERE key='release'",
        [],
    )
    .unwrap();
    drop(db);
    let mut cfg = test_config();
    cfg.release = "FB2026_03".into();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let alleles = call(
        &client,
        "query_records",
        json!({"field_catalog":{"dataset":"FBal","text":"FBal-ASSOCIATED_GENE"}}),
    )
    .await;
    assert_eq!(alleles["query_index_available"], true);
    let field = &alleles["fields"][0];
    assert_eq!(field["website_type"], "symbol");
    assert_eq!(field["data_class"], "allele");
    let keys: Vec<_> = field["query_records_selectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["field"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["associated_gene", "associated_gene_id"]);
    let ontology = call(
        &client,
        "query_records",
        json!({"field_catalog":{"dataset":"go"}}),
    )
    .await;
    let selectors = ontology["fields"][0]["query_records_selectors"]
        .as_array()
        .unwrap();
    assert_eq!(selectors.len(), 1);
    assert_eq!(selectors[0]["data_class"], "gene");
    assert_eq!(selectors[0]["field"], "go_term");
    assert_eq!(selectors[0]["operators"], json!(["ontology_term"]));
    let no_indexed_field = call(
        &client,
        "query_records",
        json!({"field_catalog":{"dataset":"gbrowse","text":"exons"}}),
    )
    .await;
    assert_eq!(no_indexed_field["total"], 1);
    assert_eq!(
        no_indexed_field["fields"][0]["query_records_selectors"],
        json!([])
    );
}

#[tokio::test]
async fn website_field_catalog_requires_matching_release() {
    let r = call_raw(
        &client().await,
        "query_records",
        json!({"field_catalog":{}}),
    )
    .await
    .unwrap();
    assert_eq!(
        r.structured_content.unwrap()["error"],
        "backend_unavailable"
    );
}

#[tokio::test]
async fn published_gbrowse_exon_counts_require_dmel_scope_and_compose() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-gbrowse-{:032x}.sqlite",
        rand::random::<u128>()
    )));
    catalog(&path.0);
    Connection::open(&path.0)
        .unwrap()
        .execute_batch(
            "UPDATE metadata SET value='FB2026_03' WHERE key='release';
             INSERT INTO metadata VALUES ('gbrowse_exon_catalog_sha256',
                 '7db2a9544e910d46eab1cafa698c32a5f16966d30077da1e7335f1dda562d258');
             INSERT INTO field_catalog VALUES ('gene','gbrowse_exon_count','GBrowse count','gbrowse-exonn',2);
             INSERT INTO named_values VALUES ('FBgn0000055','gbrowse_exon_count',5),
                                             ('FBgn0004647','gbrowse_exon_count',118);
             UPDATE records SET location_arm='2L' WHERE id='FBgn0000055';",
        )
        .unwrap();
    let mut cfg = test_config();
    cfg.release = "FB2026_03".into();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let options = call(&client, "query_records", json!({"list_options":true})).await;
    let offering: Vec<_> =
        options["options"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|class| {
                class["fields"].as_array().unwrap().iter().any(|field| {
                    field["field"] == "gbrowse_exon_count" && field["kind"] == "integer"
                })
            })
            .map(|class| &class["data_class"])
            .collect();
    assert_eq!(offering, [&json!("gene")]);
    let original = call(
        &client,
        "query_records",
        json!({"field_catalog":{"dataset":"gbrowse"}}),
    )
    .await;
    assert_eq!(original["total"], 6);
    let original_fields = original["fields"].as_array().unwrap();
    let exon = original_fields
        .iter()
        .find(|field| field["website_field"] == "gbrowse-exonn")
        .unwrap();
    assert_eq!(exon["query_records_selectors"][0]["data_class"], "gene");
    assert_eq!(
        exon["query_records_selectors"][0]["field"],
        "gbrowse_exon_count"
    );
    let linked: Vec<_> = original_fields
        .iter()
        .filter(|field| field["query_records_selectors"] != json!([]))
        .collect();
    assert_eq!(linked, [exon]);
    let count = |predicate: Value| json!({"field":"gbrowse_exon_count","predicate":predicate});
    let bounded = json!({"data_class":"gene","clauses":[
        {"field":"location_arm","predicate":{"operator":"equals","value":"2L"}},
        {"join":"and","field":"gbrowse_exon_count","predicate":{"operator":"between","min":2,"max":5}}
    ]});
    let direct = call(&client, "query_records", bounded.clone()).await;
    assert_eq!(direct["ids"], json!(["FBgn0000055"]));
    let high = count(json!({"operator":"greater_than","value":99}));
    let selected = json!(["FBgn0000055", "FBgn0004647", "FBgn0024618"]);
    let positive = call(
        &client,
        "query_records",
        json!({"data_class":"gene","species":"Dmel","clauses":[high],"within_ids":selected}),
    )
    .await;
    assert_eq!(positive["ids"], json!(["FBgn0004647"]));
    let missing = call(
        &client,
        "query_records",
        json!({"data_class":"gene","clauses":[count(json!({"operator":"is_null"}))]}),
    )
    .await;
    assert_eq!(missing["ids"], json!(["FBgn0024618"]));
    for scope in [
        json!({"species":"all"}),
        json!({"species":"Dsim"}),
        json!({"within_ids":selected}),
    ] {
        let mut arguments = bounded.clone();
        arguments
            .as_object_mut()
            .unwrap()
            .extend(scope.as_object().unwrap().clone());
        let error = call_raw(&client, "query_records", arguments)
            .await
            .unwrap()
            .structured_content
            .unwrap();
        assert_eq!(error["error"], "invalid_input");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("use species Dmel")
        );
    }

    let original = "target=fbgn\nspecies=Dmel\nAND\tgbrowse\tgbrowse-exonn\tExon count\t>5\tno\n";
    let opened = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"open","query_text":original}}),
    )
    .await;
    let portable = call(
        &client,
        "query_records",
        json!({"saved_query":{"action":"save","document":opened["document"]}}),
    )
    .await;
    assert_eq!(portable["query_text"], original);
    for (query_text, expected) in [
        (original.to_owned(), "specialized source"),
        (
            original.replace("\tgbrowse\t", "\tfbgn\t"),
            "same record class",
        ),
        (
            original.replace("\tgbrowse\tgbrowse-exonn", "\tfbgn\tfbgn-gbrowse-exonn"),
            "invalid segment field",
        ),
    ] {
        let result = call_raw(
            &client,
            "query_records",
            json!({"saved_query":{"action":"run","query_text":query_text}}),
        )
        .await
        .unwrap()
        .structured_content
        .unwrap();
        assert_eq!(result["error"], "invalid_input");
        assert!(
            result["message"].as_str().unwrap().contains(expected),
            "{result}"
        );
    }
}

#[tokio::test]
async fn ordinary_editor_autocomplete_matches_visible_text_and_pages_its_native_window() {
    use sha2::{Digest, Sha256};

    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-field-autocomplete-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    let db = Connection::open(&path.0).unwrap();
    db.execute_batch(include_str!("../data/query_field_autocomplete_schema.sql"))
        .unwrap();
    let catalog_hash = format!(
        "{:x}",
        Sha256::digest(include_bytes!("../data/query_field_catalog.json"))
    );
    let fields: Vec<_> = include_str!("../data/query_field_autocomplete_fields.txt")
        .lines()
        .collect();
    for (key, value) in [
        ("schema", "1"),
        ("scope", "website-querybuilder-autocomplete"),
        ("release", "FB2026_03"),
        ("complete", "true"),
        ("lookup_key_bytes", "12"),
        ("field_catalog_sha256", &catalog_hash),
        ("dictionary_count", &fields.len().to_string()),
        ("offset_count", &(fields.len() * 2).to_string()),
    ] {
        db.execute("INSERT INTO metadata VALUES (?,?)", (key, value))
            .unwrap();
    }
    let raw: String = (0..24)
        .map(|i| format!("stored-{i:02}\tAlias {i:02}\n"))
        .collect();
    let raw = format!("{raw}Fly\\Partner\n");
    let delimiter_offset = raw.find("Fly").unwrap().to_string();
    for (id, field) in fields.into_iter().enumerate() {
        let id = id as i64;
        db.execute(
            "INSERT INTO dictionaries VALUES (?,?,?,2)",
            (id, field, raw.as_bytes()),
        )
        .unwrap();
        db.execute(
            "INSERT INTO offsets VALUES (?,?,?)",
            (id, &b"ali"[..], &b"0"[..]),
        )
        .unwrap();
        db.execute(
            "INSERT INTO offsets VALUES (?,?,?)",
            (id, &b"\\--part"[..], delimiter_offset.as_bytes()),
        )
        .unwrap();
    }
    drop(db);
    let mut cfg = test_config();
    cfg.release = "FB2026_03".into();
    cfg.query_field_autocomplete_path = Some(path.0.clone());
    let client = client_at(&start(cfg.clone())).await;
    let catalog = call(
        &client,
        "query_records",
        json!({
            "field_catalog":{"dataset":"fbgn","text":"fbgn-SYMBOL"}
        }),
    )
    .await;
    assert_eq!(catalog["fields"][0]["autocomplete_available"], true);
    assert!(catalog["fields"][0].get("popup_values_available").is_none());

    let request = |context, limit, offset| {
        json!({
            "field_autocomplete":{"dataset":"FBgn","field":"fbgn-SYMBOL","context":context},
            "limit":limit,"offset":offset,
        })
    };
    let page = call(&client, "query_records", request("Ali", 2, 0)).await;
    assert_eq!(page["suggestions"], json!(["stored-00", "stored-01"]));
    assert_eq!(page["total"], 22);
    assert_eq!(page["source_truncated"], true);
    assert_eq!(page["next_offset"], 2);
    let last = call(&client, "query_records", request("Ali*", 100, 21)).await;
    assert_eq!(last["suggestions"], json!(["stored-21"]));
    assert_eq!(last["limit"], 22);
    assert!(last["next_offset"].is_null());
    let delimiter = call(&client, "query_records", request("Part", 22, 0)).await;
    assert_eq!(delimiter["suggestions"], json!(["Fly\\Partner"]));
    assert_eq!(delimiter["source_truncated"], false);
    for context in ["stored", " ", "0", "*Ali", "Alias missing"] {
        let empty = call(&client, "query_records", request(context, 5, 0)).await;
        assert_eq!(empty["suggestions"], json!([]));
        assert_eq!(empty["total"], 0);
        assert_eq!(empty["source_truncated"], false);
    }
    let out_of_range = call(&client, "query_records", request("Ali", 5, u32::MAX)).await;
    assert_eq!(out_of_range["suggestions"], json!([]));
    assert_eq!(out_of_range["source_truncated"], true);
    assert!(out_of_range["next_offset"].is_null());

    let too_long_context = "é".repeat(101);
    for args in [
        json!({"field_autocomplete":{"dataset":"fbal","field":"fbgn-SYMBOL","context":"A"}}),
        json!({"field_autocomplete":{"dataset":"fbgn","field":"fbgn-LOCATION_MAX","context":"1"}}),
        json!({"field_autocomplete":{"dataset":"expression","field":"expression-id","context":"adult"}}),
        json!({"field_autocomplete":{"dataset":"fbgn","field":"fbgn-SYMBOL","context":"A"},"species":"Dmel"}),
        json!({"field_autocomplete":{"dataset":"fbgn","field":"fbgn-SYMBOL","context":"A"},"field_values":{ "dataset":"fbgn", "field":"fbgn-NAME"}}),
        request("bad\nline", 10, 0),
        request(&too_long_context, 10, 0),
    ] {
        let error = call_raw(&client, "query_records", args).await.unwrap();
        assert_eq!(error.is_error, Some(true));
        assert_eq!(error.structured_content.unwrap()["error"], "invalid_input");
    }

    cfg.query_field_autocomplete_path = None;
    let disabled = client_at(&start(cfg)).await;
    let unavailable = call_raw(&disabled, "query_records", request("Ali", 10, 0))
        .await
        .unwrap();
    assert_eq!(
        unavailable.structured_content.unwrap()["error"],
        "backend_unavailable"
    );
}

#[tokio::test]
async fn projected_query_requires_the_sealed_relationship_catalog_and_standalone_arguments() {
    let path = CatalogPath(std::env::temp_dir().join(format!(
        "query-projection-unavailable-{:032x}.sqlite",
        rand::random::<u128>(),
    )));
    catalog(&path.0);
    let mut cfg = test_config();
    cfg.query_records_path = Some(path.0.clone());
    let client = client_at(&start(cfg)).await;
    let query = json!({"projected_query":{
        "target_class":"allele",
        "segments":[{"data_class":"gene","field":"symbol","predicate":{"operator":"equals","value":"Adh"}}],
    }});
    let result = call_raw(&client, "query_records", query.clone())
        .await
        .unwrap();
    let error = result.structured_content.unwrap();
    assert_eq!(error["error"], "backend_unavailable");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("relationship catalog")
    );
    let options = call(&client, "query_records", json!({"list_options":true})).await;
    assert!(options.get("projected_query").is_none());

    let mut mixed = query.clone();
    mixed["species"] = json!("all");
    let mut first_join = query.clone();
    first_join["projected_query"]["segments"][0]["join"] = json!("or");
    let mut bad_field = query.clone();
    bad_field["projected_query"]["segments"][0]["field"] = json!("unknown_query_field");
    let mut different_source = query.clone();
    different_source["projected_query"]["segments"][0]["data_class"] = json!("reference");
    let mut same_class = query;
    same_class["projected_query"]["target_class"] = json!("gene");
    for invalid in [mixed, same_class, first_join, bad_field, different_source] {
        let result = call_raw(&client, "query_records", invalid).await.unwrap();
        assert_eq!(result.structured_content.unwrap()["error"], "invalid_input");
    }
}
