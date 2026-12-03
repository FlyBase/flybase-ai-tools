mod support;
use serde_json::json;
use support::server::CallResultExt;
use support::server::{call, call_raw, client};

#[tokio::test]
async fn converts_a_mixed_batch() {
    let c = client().await;
    let s = call(&c, "convert_coordinates", json!({"coordinates": ["2R:1..10000", "3RHet:1964215..1936890", "2L:22420300..22420400", "2L:21485600", "nonsense"]})).await;
    assert_eq!(s["pair"]["from_release"], 5);
    assert_eq!(s["pair"]["to_release"], 6);
    let v = s["conversions"].as_array().unwrap();
    assert_eq!(v.len(), 5);
    assert_eq!(v[0]["status"], "mapped");
    assert_eq!(
        v[0]["to"],
        json!({"chromosome": "2R", "start": 4112496, "end": 4122495})
    );
    assert_eq!(v[1]["status"], "mapped");
    assert_eq!(v[1]["to"]["chromosome"], "3R");
    assert_eq!(v[1]["strand_flipped"], true);
    assert_eq!(v[1]["regions_spanned"], 5);
    assert_eq!(v[1]["from_length"], 27326);
    assert_eq!(v[1]["to_length"], 61424);
    assert_eq!(v[2]["status"], "partial");
    assert!(v[2]["to_length"].is_null());
    assert_eq!(v[2]["blocks"].as_array().unwrap().len(), 1);
    assert_eq!(v[3]["status"], "unmapped");
    assert_eq!(v[4]["status"], "invalid");
    assert!(
        v[4]["notes"][0]
            .as_str()
            .unwrap()
            .contains("chromosome:position")
    );
    assert_eq!(
        s["counts"],
        json!({"mapped": 2, "partial": 1, "unmapped": 1, "invalid": 1})
    );
    assert_eq!(
        s["links"]["converter"],
        "https://flybase.org/convert/coordinates"
    );
}

#[tokio::test]
async fn reverse_uses_the_published_map() {
    let c = client().await;
    let result = call(&c, "convert_coordinates", json!({
        "from_release": 6, "to_release": 5,
        "coordinates": ["3R:1300000", "3R:3293543", "Y:1865829..1865839", "2L:23141526..23141527", "2L:22527001"]
    })).await;
    let rows = result["conversions"].as_array().unwrap();
    assert_eq!(
        rows[0]["to"],
        json!({"chromosome":"3RHet","start":134383,"end":134383})
    );
    assert_eq!(rows[0]["strand_flipped"], true);
    assert_eq!(
        rows[1]["to"],
        json!({"chromosome":"U","start":7104806,"end":7104806})
    );
    assert!(!rows[1]["strand_flipped"].as_bool().unwrap_or(false));
    assert_eq!(
        rows[2]["to"],
        json!({"chromosome":"2LHet","start":236934,"end":236944})
    );
    assert_eq!(rows[3]["status"], "partial");
    assert!(rows[3]["to"].is_null());
    assert_eq!(rows[4]["status"], "unmapped");
    assert_eq!(
        result["links"]["converter"],
        "https://flybase.org/convert/coords625"
    );
}

#[tokio::test]
async fn list_options_and_unsupported_pair() {
    let c = client().await;
    let o = call(&c, "convert_coordinates", json!({"list_options": true})).await;
    assert_eq!(o["pairs"][0]["species"], "Dmel");
    assert_eq!(o["pairs"][0]["from_release"], 5);
    assert!(
        o["pairs"][0]["chromosomes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == "2LHet")
    );
    let reverse = &o["pairs"][1];
    assert_eq!(reverse["from_release"], 6);
    assert_eq!(reverse["to_release"], 5);
    assert!(
        reverse["chromosomes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == "Y")
    );
    let r = call_raw(
        &c,
        "convert_coordinates",
        json!({"from_release": 4, "to_release": 5, "coordinates": ["X:1"]}),
    )
    .await
    .unwrap();
    let e = r.json();
    assert_eq!(e["error"], "invalid_input");
    assert!(e["message"].as_str().unwrap().contains("Dmel 5 -> 6"));
    assert!(e["message"].as_str().unwrap().contains("from_release"));
    let r = call_raw(
        &c,
        "convert_coordinates",
        json!({"to_release": 7, "coordinates": ["X:1"]}),
    )
    .await
    .unwrap();
    let e = r.json();
    assert_eq!(e["error"], "invalid_input");
    assert!(e["message"].as_str().unwrap().contains("to_release"), "{e}");
    for species in [
        "Dpse",
        " dpse ",
        "D. pseudoobscura",
        "Drosophila pseudoobscura",
        "pseudoobscura",
    ] {
        let r = call_raw(&c, "convert_coordinates", json!({"species": species, "from_release": 2, "to_release": 3, "coordinates": ["XL_group1a:1"]})).await.unwrap();
        let e = r.json();
        assert_eq!(e["error"], "invalid_input");
        let message = e["message"].as_str().unwrap();
        assert!(message.contains("does not support D. pseudoobscura"));
        assert!(message.contains("legacy release 2 to 3"));
        assert!(message.contains("https://flybase.org/convert/coordinates"));
    }
}

#[tokio::test]
async fn batch_limits() {
    let c = client().await;
    let r = call_raw(&c, "convert_coordinates", json!({"coordinates": []}))
        .await
        .unwrap();
    assert_eq!(r.json()["error"], "invalid_input");
    let many: Vec<String> = (0..501).map(|i| format!("X:{}", i + 1)).collect();
    let r = call_raw(&c, "convert_coordinates", json!({"coordinates": many}))
        .await
        .unwrap();
    assert_eq!(r.json()["error"], "limit_exceeded");
}

#[tokio::test]
async fn truncated_batch_says_how_many_are_shown() {
    let c = client().await;
    let wide: Vec<String> = (0..500)
        .map(|i| format!("2LHet:{}..300000", i + 1))
        .collect();
    let r = call_raw(&c, "convert_coordinates", json!({"coordinates": wide}))
        .await
        .unwrap();
    let s = r.json();
    assert_eq!(s["truncated"], true);
    let shown = s["conversions"].as_array().unwrap().len();
    assert!(shown < 500);
    let text = r.content[0].as_text().unwrap().text.clone();
    let (summary, _) = text.split_once("\n\n").unwrap();
    assert!(
        summary.contains(&format!("Showing {shown} of 500 conversions")),
        "{summary}"
    );
    assert!(summary.contains("smaller batches"), "{summary}");
}

#[tokio::test]
async fn pages_all_blocks_of_one_range_after_a_batch() {
    let client = client().await;
    let region = "2L:1..23513712";
    let first = call(
        &client,
        "convert_coordinates",
        json!({
            "from_release": 6, "to_release": 5, "coordinates": ["X:1", region]
        }),
    )
    .await;
    let first_row = &first["conversions"][1];
    let mut blocks = first_row["blocks"].as_array().unwrap().clone();
    let expected = first_row["regions_spanned"].as_u64().unwrap() as usize + 1;
    assert!(expected > 20);
    let mut next = first_row["next_block_offset"].as_u64();
    while let Some(offset) = next {
        assert_eq!(offset as usize, blocks.len());
        let page = call(
            &client,
            "convert_coordinates",
            json!({
                "from_release": 6, "to_release": 5, "coordinates": [region], "block_offset": offset
            }),
        )
        .await;
        let row = &page["conversions"][0];
        assert_eq!(row["status"], first_row["status"]);
        for field in [
            "to",
            "from_length",
            "to_length",
            "strand_flipped",
            "regions_spanned",
        ] {
            assert_eq!(row[field], first_row[field]);
        }
        let chunk = row["blocks"].as_array().unwrap();
        assert!(!chunk.is_empty() && chunk.len() <= 20);
        blocks.extend(chunk.iter().cloned());
        next = row["next_block_offset"].as_u64();
    }
    assert_eq!(blocks.len(), expected);
    assert!(
        blocks
            .windows(2)
            .all(|pair| pair[0]["from"]["end"].as_u64().unwrap()
                < pair[1]["from"]["start"].as_u64().unwrap())
    );

    let invalid = call_raw(
        &client,
        "convert_coordinates",
        json!({
            "coordinates": ["2L:1", "2L:2"], "block_offset": 20
        }),
    )
    .await;
    assert_eq!(invalid.unwrap().json()["error"], "invalid_input");
}

#[tokio::test]
async fn oversized_inputs_only_trim_whole_conversions() {
    let client = client().await;
    let wide = format!("{}2L:1..23513712", " ".repeat(150_000));
    let first = call(
        &client,
        "convert_coordinates",
        json!({
            "from_release":6, "to_release":5, "coordinates":[wide, wide]
        }),
    )
    .await;
    let rows = first["conversions"].as_array().unwrap();
    assert_eq!(first["truncated"], true);
    assert_eq!(rows.len(), 1);
    let head = rows[0]["blocks"].as_array().unwrap();
    assert_eq!(head.len(), 20);
    assert_eq!(rows[0]["next_block_offset"], head.len());
    let next = call(
        &client,
        "convert_coordinates",
        json!({
            "from_release":6, "to_release":5, "coordinates":[wide], "block_offset":head.len()
        }),
    )
    .await;
    assert_eq!(next["truncated"], false);
    let second = &next["conversions"][0];
    assert_eq!(second["blocks"].as_array().unwrap().len(), 20);
    assert!(
        head.last().unwrap()["from"]["end"].as_u64().unwrap()
            < second["blocks"][0]["from"]["start"].as_u64().unwrap()
    );

    let too_large = "z".repeat(270_000);
    let error = call_raw(
        &client,
        "convert_coordinates",
        json!({"coordinates":[too_large]}),
    )
    .await
    .unwrap();
    assert_eq!(error.json()["error"], "limit_exceeded");
}

#[tokio::test]
async fn block_offsets_slice_short_ranges_without_changing_their_geometry() {
    let c = client().await;
    let p = json!({"coordinates":["2R:2400..3100"]});
    let a = call(&c, "convert_coordinates", p.clone()).await;
    let original = &a["conversions"][0];
    let full = original["blocks"].as_array().unwrap();
    assert_eq!(full.len(), 3);
    for offset in [0, 1, 3, 100] {
        let mut args = p.clone();
        args["block_offset"] = json!(offset);
        let b = call(&c, "convert_coordinates", args).await;
        let row = &b["conversions"][0];
        let empty_blocks: &[serde_json::Value] = &[];
        let got_blocks = row
            .get("blocks")
            .and_then(|v| v.as_array())
            .map(Vec::as_slice)
            .unwrap_or(empty_blocks);
        assert_eq!(got_blocks, &full[offset.min(full.len())..]);
        assert!(row.get("next_block_offset").is_none());
        for key in [
            "status",
            "from",
            "to",
            "from_length",
            "to_length",
            "regions_spanned",
            "strand_flipped",
        ] {
            assert_eq!(row[key], original[key]);
        }
        if offset > 0 {
            assert!(
                row["notes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|v| v.as_str().unwrap().contains(&format!("offset {offset}")))
            );
        }
    }
    for args in [
        json!({"list_options":true,"coordinates":["X:1"],"block_offset":0}),
        json!({"coordinates":[],"block_offset":0}),
        json!({"block_offset":0}),
    ] {
        let result = call_raw(&c, "convert_coordinates", args).await.unwrap();
        assert_eq!(result.json()["error"], "invalid_input");
    }
}
