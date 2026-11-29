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
            ('schema', '2'), ('release', 'FB_TEST'), ('gene_rows', '4'), ('allele_rows', '4'),
            ('insertion_rows', '1'), ('transcript_rows', '2'), ('polypeptide_rows', '1');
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
            ('FBpp0070000', 'polypeptide', 'Dmel', 'Nep3-PA');
         INSERT INTO named_values VALUES
            ('FBgn0000055', 'name_synonyms', 'First alias\nSecond alias'),
            ('FBtr0070000', 'associated_gene', 'FBgn0031081'),
            ('FBtr0307554', 'associated_gene', 'FBgn0031081'),
            ('FBtr0070000', 'length', 3537),
            ('FBtr0307554', 'length', 3100),
            ('FBpp0070000', 'predicted_mw', 89.8);
         INSERT INTO known_fields VALUES ('gene', 'antibody_information');
         INSERT INTO dictionary_catalog VALUES ('allele', 'mutagen', 2, 3, 'fixture');
         INSERT INTO dictionary VALUES
            ('allele', 'mutagen', 0, 'ethyl methanesulfonate', 1),
            ('allele', 'mutagen', 1, 'spontaneous', 1);",
    )
    .unwrap();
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
