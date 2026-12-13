//! Industry templates over HTTP: listed for everyone signed in as admin, a
//! dry run writes nothing, applying creates the plant, publishes its screens
//! and starts its internal tags at their template values.

use super::*;
use axum::body::Body;
use http::{Request, StatusCode};
use tower::ServiceExt;

async fn call(app: &Router, method: &str, uri: &str, cookie: Option<&str>) -> (StatusCode, String) {
    let mut req = Request::builder().method(method).uri(uri);
    if let Some(c) = cookie {
        req = req.header("cookie", c);
    }
    let resp = app
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn templates_need_a_session() {
    let app = test_app();
    let (status, _) = call(&app, "GET", "/api/v1/project-templates", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(
        &app,
        "POST",
        "/api/v1/project-templates/dry-fractionation/apply",
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_fractionation_template_is_listed_planned_and_applied() {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);

    let (status, body) = call(&app, "GET", "/api/v1/project-templates", Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let t = v["templates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "dry-fractionation")
        .expect("listed");
    // 6 screens and the 3D plant
    assert_eq!(t["counts"]["screens"], 7);
    assert_eq!(t["counts"]["popups"], 10);
    assert_eq!(t["counts"]["recipes"], 3);
    assert!(t["counts"]["tags"].as_u64().unwrap() > 150);

    let (status, body) = call(
        &app,
        "GET",
        "/api/v1/project-templates/dry-fractionation/project.yaml",
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("format: voltrus-project/1"));
    let (status, _) = call(
        &app,
        "GET",
        "/api/v1/project-templates/nope/project.yaml",
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A dry run plans everything and writes nothing.
    let before = state.storage.list_data_sources(None).await.unwrap().len();
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/project-templates/dry-fractionation/apply?dry_run=true",
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(
        v["plan"]["totals"]["create"].as_u64().unwrap() > 150,
        "{body}"
    );
    assert_eq!(
        state.storage.list_data_sources(None).await.unwrap().len(),
        before
    );

    // Applying creates the plant and publishes its screens.
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/project-templates/dry-fractionation/apply?publish=true",
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["plan"]["published"].as_array().unwrap().len(),
        17, // 6 screens, 10 popups, the 3D plant
        "{body}"
    );
    let tags = state.storage.list_data_sources(None).await.unwrap();
    assert!(
        tags.iter()
            .any(|t| t.device_id == "frac" && t.key == "cr101_tic_pv")
    );
    // The overview row carries the simulation of the device.
    let (on, profile, _) = state
        .storage
        .get_device_simulation("frac")
        .await
        .unwrap()
        .unwrap();
    assert!(on && profile.is_some());
    // Internal tags start at the template's values (the first recipe).
    let values = state.storage.list_internal_values().await.unwrap();
    let final_temp = values
        .iter()
        .find(|(k, ..)| k == "rcp_final_temp")
        .expect("seeded");
    assert_eq!(final_temp.1, 20.5);
    assert!(
        values
            .iter()
            .any(|(k, v, _)| k == "cr101_mode" && *v == 0.0)
    );

    // Applying again changes nothing and keeps an operator's value.
    crate::internal_tags::store(&state.storage, "rcp_final_temp", 18.0)
        .await
        .unwrap();
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/project-templates/dry-fractionation/apply",
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["plan"]["totals"]["create"], 0, "{body}");
    let values = state.storage.list_internal_values().await.unwrap();
    assert_eq!(
        values
            .iter()
            .find(|(k, ..)| k == "rcp_final_temp")
            .unwrap()
            .1,
        18.0
    );
}

/// Report definitions name other tags by ref; renaming those tags rewrites
/// the refs, so the Integrator reports keep finding them.
#[tokio::test]
async fn renaming_a_tag_rewrites_the_batch_definitions_that_name_it() {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/project-templates/dry-fractionation/apply",
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let find = |tags: &[crate::models::DataSource], key: &str| {
        tags.iter()
            .find(|t| t.device_id == "frac" && t.key == key)
            .cloned()
            .unwrap()
    };
    let tags = state.storage.list_data_sources(None).await.unwrap();
    for (old, new) in [
        ("cr101_batch", "cr101_batch_no"),
        ("cr101_yield", "cr101_olein_yield"),
    ] {
        let id = find(&tags, old).id;
        let (status, body) = send_request(
            &app,
            "PUT",
            &format!("/api/v1/data-sources/{id}"),
            None,
            Some(&cookie),
            Some(serde_json::json!({"key": new})),
        )
        .await;
        assert!(status.is_success(), "{body}");
    }
    let tags = state.storage.list_data_sources(None).await.unwrap();
    let cfg: serde_json::Value =
        serde_json::from_str(&find(&tags, "cr101_step").source_config).unwrap();
    assert_eq!(cfg["batch"]["number"], "frac/cr101_batch_no");
    let values = cfg["batch"]["values"].as_array().unwrap();
    assert!(values.iter().any(|v| v["tag"] == "frac/cr101_olein_yield"));
    assert!(!values.iter().any(|v| v["tag"] == "frac/cr101_yield"));
    // Other units' definitions are untouched.
    let cfg: serde_json::Value =
        serde_json::from_str(&find(&tags, "cr102_step").source_config).unwrap();
    assert_eq!(cfg["batch"]["number"], "frac/cr102_batch");
}

/// The liquid-food template applies: its screens publish, the simulation is
/// on for its device and the CIP program and product recipe tags start at the
/// first sets' values.
#[tokio::test]
async fn the_liquid_food_template_applies() {
    let state = seeded_admin_app_state().await;
    let app = create_router(state.clone());
    let cookie = format!("voltrus_token={}", admin_cookie(&app).await);
    let (status, body) = call(&app, "GET", "/api/v1/project-templates", Some(&cookie)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let t = v["templates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "liquid-food")
        .expect("listed");
    // 9 screens and the 3D plant
    assert_eq!(t["counts"]["screens"], 10);
    assert_eq!(t["counts"]["popups"], 9);
    assert_eq!(t["counts"]["recipes"], 6);
    assert!(t["counts"]["alarms"].as_u64().unwrap() > 50);

    let (status, body) = call(
        &app,
        "POST",
        "/api/v1/project-templates/liquid-food/apply?publish=true",
        Some(&cookie),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        v["plan"]["published"].as_array().unwrap().len(),
        19, // 9 screens, 9 popups, the 3D plant
        "{body}"
    );
    let (on, profile, _) = state
        .storage
        .get_device_simulation("food")
        .await
        .unwrap()
        .unwrap();
    assert!(on && profile.is_some());
    let values = state.storage.list_internal_values().await.unwrap();
    let get = |k: &str| values.iter().find(|(x, ..)| x == k).map(|v| v.1);
    assert_eq!(get("cip_past_ct"), Some(80.0));
    assert_eq!(get("rcp_hold_temp"), Some(75.0));
    assert_eq!(get("rf_suct_sp"), Some(-8.0));
    assert_eq!(get("cip_program_set"), Some(1.0));
}
