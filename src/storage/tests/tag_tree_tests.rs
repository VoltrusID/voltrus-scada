use crate::storage::Storage;

#[tokio::test]
async fn test_data_source_path_roundtrip() {
    let storage = Storage::new_in_memory().unwrap();
    let id = storage
        .create_data_source(
            "PT001_TEMP",
            "PT001_TEMP",
            "C",
            "#f97316",
            0.0,
            100.0,
            80.0,
            90.0,
            25.0,
            0,
            2,
            "modbus",
            "{}",
            "plc1",
            None,
            "sparkline",
        )
        .await
        .unwrap();
    let fields = serde_json::json!({"path": "Site A/Area 1/Unit 2/PT001"});
    storage.update_data_source(id, &fields).await.unwrap();
    let ds = storage.get_data_source_by_id(id).await.unwrap().unwrap();
    assert_eq!(ds.path.as_deref(), Some("Site A/Area 1/Unit 2/PT001"));
}

#[tokio::test]
async fn renaming_an_internal_tag_moves_its_last_value() {
    let storage = Storage::new_in_memory().unwrap();
    let id = storage
        .create_data_source(
            "mode",
            "Mode",
            "",
            "#888888",
            0.0,
            9.0,
            0.0,
            0.0,
            0.0,
            0,
            0,
            "internal",
            "{}",
            "internal",
            None,
            "sparkline",
        )
        .await
        .unwrap();
    storage
        .set_internal_value("mode", 3.0, 1_000)
        .await
        .unwrap();
    storage
        .update_data_source(id, &serde_json::json!({"key": "mode_select"}))
        .await
        .unwrap();
    let values = storage.list_internal_values().await.unwrap();
    assert_eq!(values, vec![("mode_select".to_string(), 3.0, 1_000)]);
}
