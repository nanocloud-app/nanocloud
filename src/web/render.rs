//! Cache busting: the build ID, the import map, and HTML template rendering.
//!
//! The mechanism ports v3's `index.php`, with one improvement: the version
//! stamp is a **content hash** of the frontend, so it changes whenever any
//! asset changes — not only when the version number is bumped.
//!
//! * Every `<link>`/`<script>`/`<img>` URL in a page carries `?v={{BUILD}}`.
//! * ES modules import each other by plain relative URLs (`./state.js`).
//!   Those would not carry `?v=`, so each page gets an **import map** that
//!   maps every module URL to its versioned URL. This covers nested and
//!   dynamic `import()`s as well.

use std::collections::BTreeMap;

use crate::hash;

/// Length of the build ID in hex characters (48 bits: collisions between
/// two frontend builds are practically impossible).
const BUILD_ID_LEN: usize = 12;

/// Problems in an HTML template. These are programming errors in `web/`,
/// caught at startup and by the tests.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("unknown placeholder {{{{{0}}}}}")]
    UnknownPlaceholder(String),

    #[error("unterminated placeholder (a '{{{{' without '}}}}')")]
    Unterminated,
}

/// Computes the build ID from every embedded file's path and SHA-256.
///
/// The result does not depend on the order the files are listed in.
pub fn build_id<'a>(files: impl IntoIterator<Item = (&'a str, [u8; 32])>) -> String {
    let sorted: BTreeMap<&str, [u8; 32]> = files.into_iter().collect();

    let mut input = Vec::with_capacity(sorted.len() * 64);
    for (path, digest) in sorted {
        input.extend_from_slice(path.as_bytes());
        input.push(0); // separator: "a" + "bc" must differ from "ab" + "c"
        input.extend_from_slice(&digest);
    }
    let mut id = hash::sha256_hex(&input);
    id.truncate(BUILD_ID_LEN);
    id
}

/// Builds the JSON body of `<script type="importmap">`.
///
/// `js_paths` are embedded paths such as `assets/js/ui/list.js`. Keys are
/// document-relative (`./assets/js/ui/list.js`), exactly as the browser
/// resolves a module's relative imports, so the map applies to pages served
/// at the top level (`/`, `/login`, ...). Relative URLs also keep NanoCloud
/// working behind a reverse proxy under a sub-path.
pub fn import_map<'a>(js_paths: impl IntoIterator<Item = &'a str>, build: &str) -> String {
    let imports: BTreeMap<String, String> = js_paths
        .into_iter()
        .map(|path| {
            let url = format!("./{path}");
            let versioned = format!("{url}?v={build}");
            (url, versioned)
        })
        .collect();

    let json = serde_json::to_string_pretty(&serde_json::json!({ "imports": imports }))
        .expect("a map of strings always serializes");
    // The JSON is placed inside a <script> element, where the sequence "</"
    // could end the element early. "<\/" is the same string in JSON.
    json.replace("</", "<\\/")
}

/// Replaces `{{NAME}}` placeholders in `template` with values from `vars`.
///
/// Placeholders without a value are an error rather than being left in the
/// page, so a typo in a template cannot ship silently.
pub fn render(template: &str, vars: &[(&str, &str)]) -> Result<String, TemplateError> {
    let mut out = String::with_capacity(template.len() + 1024);
    let mut rest = template;

    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + 2..];
        let end = after_open.find("}}").ok_or(TemplateError::Unterminated)?;
        let name = after_open[..end].trim();

        let value = vars
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| *value)
            .ok_or_else(|| TemplateError::UnknownPlaceholder(name.to_owned()))?;
        out.push_str(value);

        rest = &after_open[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The contents of every inline `<script>` element (one without `src`) in
/// `html`, byte-exact, as the browser hashes them for the CSP.
///
/// This is a simple scanner for NanoCloud's own templates, not a general
/// HTML parser: it expects lowercase tags and no `</script>` inside scripts.
/// It does skip comments, since one may well mention `<script>` (index.html
/// does): hashing from there would give the wrong hash, and the browser
/// would refuse the real script.
pub fn inline_scripts(html: &str) -> Vec<&str> {
    let mut scripts = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<script") {
        if let Some(comment) = rest[..start].find("<!--") {
            // A comment opens first: continue after it.
            let after_open = &rest[comment + "<!--".len()..];
            let Some(close) = after_open.find("-->") else {
                break;
            };
            rest = &after_open[close + "-->".len()..];
            continue;
        }
        let after_name = &rest[start + "<script".len()..];
        let Some(tag_end) = after_name.find('>') else {
            break;
        };
        let attributes = &after_name[..tag_end];
        let body_and_rest = &after_name[tag_end + 1..];
        let Some(body_end) = body_and_rest.find("</script") else {
            break;
        };
        if !has_src_attribute(attributes) {
            scripts.push(&body_and_rest[..body_end]);
        }
        rest = &body_and_rest[body_end..];
    }
    scripts
}

fn has_src_attribute(attributes: &str) -> bool {
    attributes
        .split(|c: char| c.is_ascii_whitespace())
        .any(|attribute| attribute == "src" || attribute.starts_with("src="))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_id_is_order_independent_and_content_sensitive() {
        let a = ("assets/a.js", [1u8; 32]);
        let b = ("assets/b.css", [2u8; 32]);

        let id = build_id([a, b]);
        assert_eq!(id.len(), BUILD_ID_LEN);
        assert_eq!(id, build_id([b, a]), "order must not matter");

        let changed = ("assets/a.js", [9u8; 32]);
        assert_ne!(
            id,
            build_id([changed, b]),
            "content change must change the ID"
        );

        let renamed = ("assets/z.js", [1u8; 32]);
        assert_ne!(id, build_id([renamed, b]), "rename must change the ID");
    }

    #[test]
    fn import_map_versions_every_module() {
        let json = import_map(["assets/js/main.js", "assets/js/ui/list.js"], "abc123");
        let map: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            map["imports"]["./assets/js/main.js"],
            "./assets/js/main.js?v=abc123"
        );
        assert_eq!(
            map["imports"]["./assets/js/ui/list.js"],
            "./assets/js/ui/list.js?v=abc123"
        );
    }

    #[test]
    fn import_map_cannot_close_the_script_element() {
        let json = import_map(["assets/js/</script>.js"], "x");
        assert!(!json.contains("</"), "{json}");
    }

    #[test]
    fn inline_scripts_are_found_exactly() {
        let html = "<script>\n  a()\n</script>\
                    <script type=\"module\" src=\"x.js\"></script>\
                    <script type=\"importmap\">{}</script><p>";
        assert_eq!(inline_scripts(html), vec!["\n  a()\n", "{}"]);
        assert!(inline_scripts("<p>no scripts</p>").is_empty());
    }

    #[test]
    fn script_tags_inside_comments_are_not_scripts() {
        let html = "<!-- before any <script type=\"module\"> -->\
                    <script type=\"importmap\">{}</script>\
                    <!-- <script>old()</script> --><script>a()</script>\
                    <!-- unterminated <script>x()</script>";
        assert_eq!(inline_scripts(html), vec!["{}", "a()"]);
    }

    #[test]
    fn render_replaces_placeholders() {
        let html = render(
            "<a href=\"x.css?v={{BUILD}}\">{{ BUILD }}</a>",
            &[("BUILD", "b1")],
        )
        .unwrap();
        assert_eq!(html, "<a href=\"x.css?v=b1\">b1</a>");
    }

    #[test]
    fn render_rejects_unknown_and_unterminated_placeholders() {
        assert_eq!(
            render("{{NOPE}}", &[("BUILD", "b1")]),
            Err(TemplateError::UnknownPlaceholder("NOPE".into()))
        );
        assert_eq!(
            render("a {{BUILD", &[("BUILD", "b1")]),
            Err(TemplateError::Unterminated)
        );
    }
}
