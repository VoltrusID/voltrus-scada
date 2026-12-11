//! `/custom/`: the customer's pages from the custom folder, and the client
//! library built into the server.

use axum::body::Body;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use tower_http::services::ServeDir;

/// The browser client, one ES module (docs/custom-web-ui.md).
pub const CLIENT_LIBRARY: &str = include_str!("../../../sdks/voltrus-live/voltrus-live.js");

/// The component set built on it (docs/custom-web-ui.md#components).
pub const COMPONENTS: &str = include_str!("../../../sdks/voltrus-live/voltrus-components.js");

fn module(source: &'static str) -> Response {
    if !super::settings().enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        source,
    )
        .into_response()
}

/// `GET /custom/voltrus-live.js`
pub async fn client_library() -> Response {
    module(CLIENT_LIBRARY)
}

/// `GET /custom/voltrus-components.js`
pub async fn components() -> Response {
    module(COMPONENTS)
}

/// `GET /custom` goes to `/custom/`.
pub async fn index_redirect() -> Redirect {
    Redirect::permanent("/custom/")
}

/// `GET /custom/` lists the pages; `GET /custom/<page>/...` serves files.
pub async fn page(req: Request) -> Response {
    let settings = super::settings();
    if !settings.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }
    let path = req.uri().path();
    let rest = path.strip_prefix("/custom").unwrap_or(path);
    if rest == "/" || rest.is_empty() {
        return listing(&settings.dir).await;
    }
    // ServeDir resolves the path inside the folder and refuses `..`.
    let mut uri = rest.to_string();
    if let Some(q) = req.uri().query() {
        uri.push('?');
        uri.push_str(q);
    }
    let (mut parts, body) = req.into_parts();
    let Ok(new_uri) = uri.parse() else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    parts.uri = new_uri;
    let req = Request::from_parts(parts, body);
    let mut service = ServeDir::new(&settings.dir).append_index_html_on_directories(true);
    match service.try_call(req).await {
        Ok(res) => {
            let mut res = res.map(Body::new);
            // A redirect to the folder with a trailing slash comes back
            // without the /custom prefix it was stripped of.
            if res.status().is_redirection()
                && let Some(loc) = res.headers().get(header::LOCATION).cloned()
                && let Ok(loc) = loc.to_str()
                && loc.starts_with('/')
                && let Ok(v) = HeaderValue::from_str(&format!("/custom{loc}"))
            {
                res.headers_mut().insert(header::LOCATION, v);
            }
            // Integrators edit pages in place: always revalidate.
            res.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
            res
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// The folders of the custom folder that hold an `index.html`.
async fn listing(dir: &std::path::Path) -> Response {
    let mut pages = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            if tokio::fs::metadata(entry.path().join("index.html"))
                .await
                .is_ok_and(|m| m.is_file())
            {
                pages.push(name);
            }
        }
    }
    pages.sort();
    let items: String = pages
        .iter()
        .map(|p| {
            let href: String = url_escape(p);
            format!(
                "<li><a href=\"/custom/{href}/\">{}</a></li>",
                html_escape(p)
            )
        })
        .collect();
    let body = if pages.is_empty() {
        "<p>No custom pages yet. Put a folder with an <code>index.html</code> into the custom folder (docs/custom-web-ui.md).</p>".to_string()
    } else {
        format!("<ul>{items}</ul>")
    };
    let mut res = Html(format!(
        "<!doctype html><meta charset=\"utf-8\"><title>Custom pages</title><h1>Custom pages</h1>{body}"
    ))
    .into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn url_escape(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The component set draws the HMI's ISA-101 symbols with their own paths.
    #[test]
    fn components_use_the_hmi_symbol_paths() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/symbols");
        for name in [
            "isa_pump_centrifugal",
            "isa_tank",
            "isa_valve",
            "isa_compressor",
        ] {
            let text = std::fs::read_to_string(format!("{dir}/{name}.json")).unwrap();
            let sym: serde_json::Value = serde_json::from_str(&text).unwrap();
            for layer in sym["layers"].as_array().unwrap() {
                let d = layer["d"].as_str().unwrap();
                assert!(
                    COMPONENTS.contains(d),
                    "{name}: path {d} not in voltrus-components.js"
                );
            }
        }
    }

    #[test]
    fn escapes_page_names() {
        assert_eq!(html_escape("<a&\"b>"), "&lt;a&amp;&quot;b&gt;");
        assert_eq!(url_escape("plant 1/x"), "plant%201%2Fx");
    }
}
