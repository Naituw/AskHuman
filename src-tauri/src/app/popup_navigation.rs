//! Keep each window on its initial document even when navigation bypasses DOM click handlers.
use tauri::{Config, Url};

pub fn document_url(config: &Config, route: &str) -> tauri::Result<Url> {
    let base = if tauri::is_dev() {
        config.build.dev_url.clone()
    } else {
        None
    }
    .unwrap_or_else(|| {
        Url::parse(if cfg!(target_os = "windows") {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        })
        .expect("valid app origin")
    });
    base.join(route).map_err(tauri::Error::InvalidUrl)
}

pub fn allows(document: &Url, destination: &Url) -> bool {
    // Wry also reports subframe navigation on macOS. Mermaid uses sandboxed, script-free data
    // documents, HTML previews use the isolated `askhuman-html` custom URI scheme (with its own
    // offline CSP header), and empty frames can load about:blank before their final document.
    if destination.as_str() == "about:blank"
        || destination
            .as_str()
            .starts_with("data:text/html;charset=UTF-8;base64,")
        || destination.scheme() == "askhuman-html"
        || (destination.scheme() == "http"
            && destination.host_str() == Some("askhuman-html.localhost"))
    {
        return true;
    }
    // Pin the chosen entry (index.html or secondary.html) and its complete query.
    // Allowing every app-origin path would admit Tauri's SPA fallback.
    let mut destination = destination.clone();
    destination.set_fragment(None);
    &destination == document
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_window_can_only_load_its_original_document_and_query() {
        for base in [
            "tauri://localhost/",
            "http://tauri.localhost/",
            "http://localhost:5180/",
        ] {
            for route in [
                "index.html?view=popup&lang=en&effect=solid",
                "index.html?view=popup-inbox&lang=zh&effect=solid",
                "secondary.html?view=settings&lang=en&tab=agents%23title&effect=glass",
                "secondary.html?view=interject&lang=zh&session=a%26b",
                "secondary.html?view=popup-mini&lang=en&theme=dark",
                "secondary.html?view=popup-flight",
                "secondary.html?view=popup-peek&slot=0&lang=en&theme=dark",
                "secondary.html?view=away-capsule&lang=en",
            ] {
                let document = Url::parse(base).unwrap().join(route).unwrap();
                assert!(allows(&document, &document));
                assert!(allows(&document, &document.join("#heading").unwrap()));
                let mut other_entry = document.clone();
                other_entry.set_path(if document.path() == "/index.html" {
                    "/secondary.html"
                } else {
                    "/index.html"
                });
                assert!(!allows(&document, &other_entry));
                for target in [
                    "/Users/test/My%20Report.md:82:5",
                    "docs/report.md#L8",
                    "index.html",
                    "secondary.html",
                    "?view=settings",
                    "?view=popup-inbox",
                    "?view=interject&lang=zh&session=other",
                    "?view=popup&lang=en&effect=glass",
                    "https://example.com/",
                    "file:///Users/test/report.md",
                    "data:text/html,<h1>file</h1>",
                ] {
                    assert!(
                        !allows(&document, &document.join(target).unwrap()),
                        "unexpected navigation from {document} to {target}"
                    );
                }
            }
        }
    }

    #[test]
    fn sandboxed_diagram_documents_still_load() {
        let document = Url::parse("tauri://localhost/index.html?view=popup-inbox").unwrap();
        for frame in [
            "about:blank",
            "data:text/html;charset=UTF-8;base64,PHN2Zz48L3N2Zz4=",
            "askhuman-html://localhost/abcdef123456",
            "http://askhuman-html.localhost/abcdef123456",
        ] {
            assert!(allows(&document, &Url::parse(frame).unwrap()));
        }
    }
}
