mod support;

use serde_json::json;
use support::server::{call, call_raw, client, client_at, start};

#[tokio::test]
async fn calls_release_suggestions_through_mcp() {
    let path = std::env::temp_dir().join(format!(
        "flybase-quicksearch-suggestions-integration-{}.sqlite",
        rand::random::<u64>()
    ));
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT);
         INSERT INTO metadata VALUES ('schema','1'), ('release','FB_TEST'),
            ('scope','quicksearch-suggestions'), ('complete','true'), ('lookup_key_bytes','12'),
            ('dictionary_count','9'), ('offset_count','9');
         CREATE TABLE dictionaries (id INTEGER PRIMARY KEY, name TEXT UNIQUE, raw BLOB, offset_count INTEGER);
         CREATE TABLE offsets (dictionary_id INTEGER, key BLOB, value BLOB, PRIMARY KEY (dictionary_id, key));",
    )
    .unwrap();
    let raw = b"smo\tsmo\nDvir\\smoky\tDvir\\smoky\n";
    for (index, dictionary) in [
        "fbgn-SYMBOL",
        "fbgn-INTERPRO_DOMAINS",
        "cv-GO",
        "cv-molecular_function",
        "cv-biological_process",
        "cv-cellular_component",
        "fbrf-AUTHORS",
        "fbrf-PARENT_PUBLICATION_ABBREVIATION",
        "fbrf-PUBLICATION_TYPE",
    ]
    .into_iter()
    .enumerate()
    {
        let id = index as i64 + 1;
        let name = format!("indices/FBSQLdicts/{dictionary}.full.dict");
        db.execute(
            "INSERT INTO dictionaries VALUES (?1, ?2, ?3, 1)",
            rusqlite::params![id, name, raw.as_slice()],
        )
        .unwrap();
        db.execute(
            "INSERT INTO offsets VALUES (?1, x'5c2d2d736d6f', x'38')",
            [id],
        )
        .unwrap();
    }
    drop(db);

    let mut config = support::test_config();
    config.quicksearch_suggestions_path = Some(path.clone());
    let conn = client_at(&start(config)).await;
    let tool = "quick_search_suggestions";
    let query = json!({"scope": "gene_symbol", "query": "| 1 Smo*"});
    let result = call(&conn, tool, query.clone()).await;
    assert_eq!(result["release"], "FB_TEST");
    assert_eq!(result["scope"], "gene_symbol");
    assert_eq!(result["query"], "| 1 Smo*");
    assert_eq!(result["max_suggestions"], 22);
    assert_eq!(result["suggestions"], json!(["smo", "Dvir\\smoky"]));

    for invalid in ["", "a\nb"] {
        let result = call_raw(
            &conn,
            tool,
            json!({"scope": "gene_symbol", "query": invalid}),
        )
        .await
        .unwrap();
        assert_eq!(result.is_error, Some(true));
        assert_eq!(result.structured_content.unwrap()["error"], "invalid_input");
    }
    let unconfigured = call_raw(&client().await, tool, query).await.unwrap();
    assert_eq!(unconfigured.is_error, Some(true));
    assert_eq!(
        unconfigured.structured_content.unwrap()["error"],
        "backend_unavailable"
    );
    std::fs::remove_file(path).unwrap();
}
