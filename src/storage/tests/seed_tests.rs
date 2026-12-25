//! First-start seeding of tags and screens (settings_seed.rs).

use crate::storage::Storage;

fn meter() -> crate::models::DeviceConfig {
    serde_json::from_value(serde_json::json!({
        "id": "meter", "ip": "127.0.0.1",
        "registers": [{"name": "voltage", "address": 0}, {"name": "power_factor", "address": 2}],
    }))
    .unwrap()
}

#[tokio::test]
async fn an_empty_config_starts_with_an_empty_project() {
    let storage = Storage::new_in_memory().unwrap();
    storage.seed_database(&[]).await.unwrap();
    storage.seed_database(&[]).await.unwrap();
    assert!(storage.list_data_sources(None).await.unwrap().is_empty());
    assert!(
        storage.list_devices().await.unwrap().is_empty(),
        "no PLTS demo screens"
    );
}

#[tokio::test]
async fn deleted_seeded_tags_and_screens_stay_deleted_after_a_restart() {
    let storage = Storage::new_in_memory().unwrap();
    storage.seed_database(&[meter()]).await.unwrap();
    let tags = storage.list_data_sources(None).await.unwrap();
    assert_eq!(tags.len(), 2);
    assert_eq!(storage.list_devices().await.unwrap().len(), 1);

    for tag in &tags {
        storage.delete_data_source(tag.id).await.unwrap();
    }
    storage.delete_device("meter").await.unwrap();
    // The next start seeds nothing again.
    storage.seed_database(&[meter()]).await.unwrap();
    assert!(storage.list_data_sources(None).await.unwrap().is_empty());
    assert!(storage.list_devices().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_database_with_tags_is_never_seeded_later() {
    let storage = Storage::new_in_memory().unwrap();
    // An existing database from an earlier version: tags, no seeded flag.
    storage.seed_database(&[meter()]).await.unwrap();
    storage
        .delete_setting("first_start_tags_seeded")
        .await
        .unwrap();
    storage.seed_database(&[meter()]).await.unwrap();
    for tag in storage.list_data_sources(None).await.unwrap() {
        storage.delete_data_source(tag.id).await.unwrap();
    }
    storage.seed_database(&[meter()]).await.unwrap();
    assert!(storage.list_data_sources(None).await.unwrap().is_empty());
}
