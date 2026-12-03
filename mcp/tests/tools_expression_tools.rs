mod support;
use rusqlite::Connection;
use serde_json::json;
use support::server::CallResultExt;
use support::server::{call, call_raw};

#[tokio::test]
async fn expression_tools_preserve_pattern_and_owner_through_evidence_and_combinations() {
    let mut cfg = support::test_config();
    let path = std::env::temp_dir().join(format!(
        "expression-tools-{:032x}.sqlite",
        rand::random::<u128>()
    ));
    let db = Connection::open(&path).unwrap();
    db.execute_batch(r#"
        create table metadata(key,value);
        insert into metadata values('schema','1'),('release','FB_TEST'),('complete','true');
        create table coordinates(position,term,pattern);
        insert into coordinates values(1,'FBdv:00005336',1),(3,'FBbt:00003684',1),
            (1,'FBdv:00005336',2),(3,'FBbt:00003684',3);
        create table owners(pattern,owner);
        insert into owners values(1,'FBti0000001'),(2,'FBti0000002'),(3,'FBti0000003');
        create table alleles(owner,allele);
        insert into alleles values('FBti0000001','FBal0000001'),
            ('FBti0000002','FBal0000002'),('FBti0000003','FBal0000002');
        create table components(allele,combination);
        insert into components values('FBal0000001','FBco0000001'),('FBal0000002','FBco0000001');
        create table observations(pattern,owner,body);
        insert into observations values
            (1,'FBti0000001','{"owner_id":"FBti0000001","expression_id":"FBex0000001","publication_ids":["FBrf0000001"]}'),
            (1,'FBti0000001','{"owner_id":"FBti0000001","expression_id":"FBex0000001","publication_ids":["FBrf0000002"]}');"#).unwrap();
    for (owner, allele) in [
        ("FBti0000004", "FBal0000004"),
        ("FBti0000005", "FBal0000005"),
    ] {
        db.execute("insert into owners values(4,?)", [owner])
            .unwrap();
        db.execute("insert into alleles values(?,?)", (owner, allele))
            .unwrap();
        db.execute(
            "insert into observations values(4,?,?)",
            (
                owner,
                json!({"owner_id":owner,"note":"x".repeat(180_000)}).to_string(),
            ),
        )
        .unwrap();
    }
    db.execute("insert into coordinates values(3,'FBbt:00010000',4)", [])
        .unwrap();
    drop(db);
    cfg.expression_tools_path = Some(path.clone());
    let base = support::server::start(cfg);
    std::fs::remove_file(path).unwrap();
    let c = support::server::client_at(&base).await;
    let args = |view, offset| json!({"stage":"FBdv:00005336","anatomy":"FBbt:00003684","result_type":view,"limit":1,"offset":offset});
    let result = call(&c, "find_expression_tools", args("alleles", 0)).await;
    assert_eq!(
        result["items"],
        json!([{"allele_id":"FBal0000001","source_record_count":1}])
    );
    let combos = call(
        &c,
        "find_expression_tools",
        args("split_system_combinations", 0),
    )
    .await;
    assert_eq!(
        combos["items"][0]["matching_component_ids"],
        json!(["FBal0000001"])
    );
    assert_eq!(
        combos["items"][0]["component_ids"],
        json!(["FBal0000001", "FBal0000002"])
    );
    // Filtering by one component selects a combination while retaining all
    // components that independently matched the supplied anatomy.
    let single = call(
        &c,
        "find_expression_tools",
        json!({"anatomy":"FBbt:00003684",
        "result_type":"split_system_combinations","allele_id":"FBal0000001"}),
    )
    .await;
    assert_eq!(
        single["items"][0]["matching_component_ids"],
        json!(["FBal0000001", "FBal0000002"])
    );
    for offset in 0..2 {
        let obs = call(&c, "find_expression_tools", args("observations", offset)).await;
        assert_eq!(
            obs["items"][0]["publication_ids"],
            json!([format!("FBrf000000{}", offset + 1)])
        );
        assert_eq!(
            obs["items"][0]["associated_allele_ids"],
            json!(["FBal0000001"])
        );
        assert_eq!(obs["next_offset"], json!((offset == 0).then_some(1)));
    }
    let empty = call(&c, "find_expression_tools", args("observations", 2)).await;
    assert_eq!(empty["items"], json!([]));
    let wide_args =
        |offset| json!({"anatomy":"FBbt:00010000","result_type":"observations","offset":offset});
    let first = call(&c, "find_expression_tools", wide_args(0)).await;
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(first["next_offset"], 1);
    let second = call(&c, "find_expression_tools", wide_args(1)).await;
    assert_eq!(second["items"][0]["owner_id"], "FBti0000005");
    assert!(second["next_offset"].is_null());
    for bad in [
        json!({"stage":"FBbt:00003684"}),
        json!({"anatomy_qualifier":"FBcv:0000059"}),
    ] {
        let e = call_raw(&c, "find_expression_tools", bad).await.unwrap();
        assert_eq!(e.json()["error"], "invalid_input");
    }
}
