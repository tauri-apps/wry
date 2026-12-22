// Copyright 2020-2023 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! This is an internal implementation detail used by the Android backend to inject
//! initialization scripts when `addDocumentStartJavaScript` is not supported.

use base64::{Engine, prelude::BASE64_STANDARD};
use dom_query::Document;
use http::{
  HeaderMap, Response as HttpResponse,
  header::{CONTENT_SECURITY_POLICY, CONTENT_TYPE, Entry, HeaderValue},
};
use sha2::{Digest, Sha256};
use std::borrow::Cow;

use crate::InitializationScript;

pub fn inject_scripts_into_html(
  mut response: HttpResponse<Cow<'static, [u8]>>,
  scripts: &[InitializationScript],
) -> HttpResponse<Cow<'static, [u8]>> {
  if scripts.is_empty() {
    return response;
  }

  let should_inject_scripts = response
    .headers()
    .get(CONTENT_TYPE)
    // Content-Type must begin with the media type, but is case-insensitive.
    // It may also be followed by any number of semicolon-delimited key value pairs.
    // We don't care about these here.
    // source: https://httpwg.org/specs/rfc9110.html#rfc.section.8.3.1
    .and_then(|content_type| content_type.to_str().ok())
    .map(|content_type_str| content_type_str.to_lowercase().starts_with("text/html"))
    .unwrap_or_default();

  if !should_inject_scripts {
    return response;
  }

  let document = Document::from(String::from_utf8_lossy(response.body()).as_ref());
  let nonce = update_csp(response.headers_mut(), scripts, generate_csp_nonce);

  // Get or create head element
  let head = document.head().unwrap_or_else(|| {
    let html = document.html_root();
    let head = document.tree.new_element("head");
    html.prepend_child(&head);
    head
  });

  // Iterate in reverse order since we are prepending each script to the head tag
  for script in scripts.iter().rev().map(|s| &s.script) {
    let script_tag = document.tree.new_element("script");
    script_tag.set_text(script.as_str());
    if let Some(nonce) = &nonce {
      script_tag.set_attr("nonce", nonce);
    }
    head.prepend_child(&script_tag);
  }

  *response.body_mut() = Cow::Owned(document.html().as_bytes().to_vec());
  response
}

fn update_csp(
  headers: &mut HeaderMap,
  scripts: &[InitializationScript],
  generate_nonce: impl FnOnce() -> Option<String>,
) -> Option<String> {
  let Entry::Occupied(mut entry) = headers.entry(CONTENT_SECURITY_POLICY) else {
    return None;
  };

  // Android passes response headers in a Java map. Coalesce repeated fields into
  // a policy list so the WebView still enforces every policy.
  let policies: Vec<_> = entry
    .iter()
    .flat_map(|header| header.as_bytes().split(|&byte| byte == b','))
    .map(CspPolicy::parse)
    .filter(|policy| !policy.directives.is_empty())
    .collect();

  // Under 'unsafe-hashes', adding hashes can also authorize matching inline
  // handlers or javascript: navigations. A nonce authorizes only the script tags.
  let needs_nonce = policies
    .iter()
    .flat_map(|policy| policy.script_directives.iter().flatten())
    .flat_map(|directive| directive.sources.split_ascii_whitespace())
    .any(|source| source.eq_ignore_ascii_case("'unsafe-hashes'"));

  let nonce = needs_nonce.then(generate_nonce).flatten();
  let sources = match &nonce {
    Some(nonce) => vec![format!("'nonce-{nonce}'")],
    // Keep the policy restrictions if secure randomness is unavailable.
    None if needs_nonce => Vec::new(),
    None => {
      let mut hashes = Vec::new();
      for script in scripts {
        let hash = hash_script(&script.script);
        if !hashes.contains(&hash) {
          hashes.push(hash);
        }
      }
      hashes
    }
  };

  let serialized = policies
    .into_iter()
    .map(|policy| policy.with_script_sources(&sources))
    .collect::<Vec<_>>()
    .join(", ");
  let mut header = HeaderValue::from_str(&serialized).ok()?;
  header.set_sensitive(entry.iter().any(HeaderValue::is_sensitive));
  entry.insert(header);

  nonce
}

struct ScriptDirective<'a> {
  index: usize,
  name: &'a str,
  sources: &'a str,
}

struct CspPolicy<'a> {
  directives: Vec<Cow<'a, str>>,
  script_directives: [Option<ScriptDirective<'a>>; 2],
}

impl<'a> CspPolicy<'a> {
  fn parse(policy: &'a [u8]) -> Self {
    let mut directives = Vec::new();
    let mut script_src_elem = None;
    let mut script_src = None;
    let mut default_src = None;

    // CSP parsing skips empty and non-ASCII directives, even in mixed headers.
    for directive in policy
      .split(|&byte| byte == b';')
      .filter_map(|directive| std::str::from_utf8(directive).ok())
      .filter(|directive| directive.is_ascii())
      .map(str::trim_ascii)
      .filter(|directive| !directive.is_empty())
    {
      let (name, sources) = directive
        .split_once(|character: char| character.is_ascii_whitespace())
        .unwrap_or((directive, ""));
      let target = ScriptDirective {
        index: directives.len(),
        name,
        sources,
      };

      // The first directive of each name wins, even when its source list is empty.
      if name.eq_ignore_ascii_case("script-src-elem") {
        script_src_elem.get_or_insert(target);
      } else if name.eq_ignore_ascii_case("script-src") {
        script_src.get_or_insert(target);
      } else if name.eq_ignore_ascii_case("default-src") {
        default_src.get_or_insert(target);
      }

      directives.push(Cow::Borrowed(directive));
    }

    // Older WebViews can ignore script-src-elem. Preserve their script-src
    // fallback, inheriting default-src without editing the other resource rules.
    let fallback = script_src.or_else(|| {
      default_src.map(|directive| ScriptDirective {
        index: directives.len(),
        name: "script-src",
        sources: directive.sources,
      })
    });
    let script_directives = [script_src_elem, fallback]
      .map(|directive| directive.filter(|directive| !allows_inline_scripts(directive.sources)));

    Self {
      directives,
      script_directives,
    }
  }

  fn with_script_sources(mut self, additions: &[String]) -> String {
    if !additions.is_empty() {
      for directive in self.script_directives.into_iter().flatten() {
        let mut sources: Vec<_> = directive
          .sources
          .split_ascii_whitespace()
          .filter(|source| !source.eq_ignore_ascii_case("'none'"))
          .collect();
        for source in additions {
          if !sources.contains(&source.as_str()) {
            sources.push(source);
          }
        }
        let updated = Cow::Owned(format!("{} {}", directive.name, sources.join(" ")));
        if let Some(existing) = self.directives.get_mut(directive.index) {
          *existing = updated;
        } else {
          self.directives.push(updated);
        }
      }
    }

    self.directives.join("; ")
  }
}

fn allows_inline_scripts(sources: &str) -> bool {
  let mut tokens = sources.split_ascii_whitespace();
  tokens
    .clone()
    .any(|source| source.eq_ignore_ascii_case("'unsafe-inline'"))
    && !tokens.any(|source| {
      source.eq_ignore_ascii_case("'strict-dynamic'") || is_nonce_or_hash_source(source)
    })
}

fn is_nonce_or_hash_source(source: &str) -> bool {
  let Some(expression) = source
    .strip_prefix('\'')
    .and_then(|source| source.strip_suffix('\''))
  else {
    return false;
  };

  // Chromium also accepts the dashed spellings of the SHA algorithms.
  let Some(prefix) = [
    "nonce-", "sha256-", "sha384-", "sha512-", "sha-256-", "sha-384-", "sha-512-",
  ]
  .into_iter()
  .find(|prefix| {
    expression
      .get(..prefix.len())
      .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
  }) else {
    return false;
  };

  let value = &expression[prefix.len()..];
  let base64 = value.trim_end_matches('=');
  let padding = value.len() - base64.len();
  if base64.is_empty()
    || padding > 2
    || !base64
      .bytes()
      .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'-' | b'_'))
  {
    return false;
  }

  // Nonces are matched as strings. Chromium decodes hash sources with
  // optional padding before considering them for 'unsafe-inline'.
  prefix == "nonce-"
    || match base64.len() % 4 {
      0 => padding == 0,
      2 => true,
      3 => padding <= 1,
      _ => false,
    }
}

fn generate_csp_nonce() -> Option<String> {
  let mut bytes = [0; 16];
  #[cfg(target_os = "android")]
  {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")
      .and_then(|mut file| file.read_exact(&mut bytes))
      .ok()?;
  }
  #[cfg(not(target_os = "android"))]
  getrandom::fill(&mut bytes).ok()?;

  Some(BASE64_STANDARD.encode(bytes))
}

fn hash_script(script: &str) -> String {
  let mut hasher = Sha256::new();
  hasher.update(script);
  let hash = hasher.finalize();
  format!("'sha256-{}'", BASE64_STANDARD.encode(hash))
}

#[cfg(test)]
mod tests {
  use super::*;
  use http::StatusCode;

  #[test]
  fn test_no_scripts_returns_original_response() {
    let body = "<html><head></head><body>Test</body></html>";

    let result = run(body, "text/html", vec![]);

    assert_eq!(result, body);
  }

  #[test]
  fn test_non_html_response_not_modified() {
    let body = r#"{"key": "value"}"#;
    let scripts = vec!["console.log('test');".to_string()];

    let result = run(body, "application/json", scripts);

    assert_eq!(result, body);
  }

  #[test]
  fn test_inject_single_script() {
    let body = "<html><head></head><body>Content</body></html>";
    let scripts = vec!["console.log('injected');".to_string()];

    let result = run(body, "text/html", scripts);

    assert_eq!(
      result,
      "<html><head><script>console.log('injected');</script></head><body>Content</body></html>"
    );
  }

  #[test]
  fn test_inject_multiple_scripts() {
    let body = "<html><head></head><body>Content</body></html>";
    let scripts = vec![
      "var first = 1;".to_owned(),
      "let second = 2;".to_owned(),
      "const third = 3;".to_owned(),
      "window.test = () => console.log('test');".to_owned(),
    ];

    let result = run(body, "text/html", scripts);

    assert_eq!(
      result,
      "<html><head><script>var first = 1;</script><script>let second = 2;</script><script>const third = 3;</script><script>window.test = () => console.log('test');</script></head><body>Content</body></html>"
    );
  }

  #[test]
  fn test_inject_script_creates_head_if_missing() {
    let body = "<html><body>Content</body></html>";
    let scripts = vec!["console.log('test');".to_string()];

    let result = run(body, "text/html", scripts);

    assert_eq!(
      result,
      "<html><head><script>console.log('test');</script></head><body>Content</body></html>"
    );
  }

  #[test]
  fn test_inject_script_creates_html_structure_if_missing() {
    let body = "Just some text";
    let scripts = vec!["console.log('test');".to_string()];

    let result = run(body, "text/html", scripts);

    assert_eq!(
      result,
      "<html><head><script>console.log('test');</script></head><body>Just some text</body></html>"
    );
  }

  #[test]
  fn test_csp_header_updated_with_script_hashes() {
    let body = "<html><head></head><body>Content</body></html>";
    let mut response = create_response(body, "text/html");
    response.headers_mut().insert(
      CONTENT_SECURITY_POLICY,
      HeaderValue::from_static("default-src 'self'"),
    );

    let script_code = "console.log('test');";
    let scripts = vec![script_code.to_string()];

    let scripts: Vec<InitializationScript> = scripts
      .into_iter()
      .map(|script| InitializationScript {
        script,
        for_main_frame_only: true,
      })
      .collect();
    let result = inject_scripts_into_html(response, &scripts);
    let result_body = String::from_utf8_lossy(result.body()).to_string();
    let csp = result.headers().get(CONTENT_SECURITY_POLICY).unwrap();
    let csp_str = csp.to_str().unwrap();

    assert_eq!(
      result_body,
      "<html><head><script>console.log('test');</script></head><body>Content</body></html>"
    );
    assert_eq!(
      csp_str,
      "default-src 'self'; script-src 'self' 'sha256-3x8DE279hr8o/Aq0dEdH4WApIwn5rbRKhugPzn6Bofw='"
    );
  }

  const SCRIPT: &str = "console.log('test');";
  const HASH: &str = "'sha256-3x8DE279hr8o/Aq0dEdH4WApIwn5rbRKhugPzn6Bofw='";

  #[test]
  fn test_csp_preserves_script_src_attr_and_directive_values() {
    assert_eq!(
      run_csp("script-src 'self'; script-src-attr 'none'"),
      format!("script-src 'self' {HASH}; script-src-attr 'none'")
    );

    let csp =
      "default-src 'self'; SCRIPT-SRC\t'self'; Script-Src-Attr 'none'; report-uri /csp/script-src";
    assert_eq!(
      run_csp(csp),
      format!(
        "default-src 'self'; SCRIPT-SRC 'self' {HASH}; Script-Src-Attr 'none'; report-uri /csp/script-src"
      )
    );
  }

  #[test]
  fn test_csp_authorizes_script_elements_and_their_fallback() {
    for (csp, expected) in [
      (
        "script-src 'self'; script-src-elem https://scripts.example",
        format!("script-src 'self' {HASH}; script-src-elem https://scripts.example {HASH}"),
      ),
      (
        "default-src 'self'; script-src-elem 'self'; script-src-attr 'none'",
        format!(
          "default-src 'self'; script-src-elem 'self' {HASH}; script-src-attr 'none'; script-src 'self' {HASH}"
        ),
      ),
      (
        "script-src-elem 'none'; script-src-attr 'none'",
        format!("script-src-elem {HASH}; script-src-attr 'none'"),
      ),
      (
        "script-src 'unsafe-inline'; script-src-elem 'none'",
        format!("script-src 'unsafe-inline'; script-src-elem {HASH}"),
      ),
      (
        "script-src 'self'; script-src-elem 'unsafe-inline'",
        format!("script-src 'self' {HASH}; script-src-elem 'unsafe-inline'"),
      ),
    ] {
      assert_eq!(run_csp(csp), expected, "{csp}");
    }
  }

  #[test]
  fn test_csp_handles_empty_source_lists_and_none() {
    for csp in ["script-src", "script-src 'none'", "script-src 'NONE'"] {
      assert_eq!(run_csp(csp), format!("script-src {HASH}"), "{csp}");
    }
    assert_eq!(
      run_csp("default-src 'none'; img-src 'self'"),
      format!("default-src 'none'; img-src 'self'; script-src {HASH}")
    );
  }

  #[test]
  fn test_csp_updates_only_the_first_duplicate_directive() {
    let csp = ";; script-src; SCRIPT-SRC 'unsafe-inline'; default-src 'none'; ;";
    assert_eq!(
      run_csp(csp),
      format!("script-src {HASH}; SCRIPT-SRC 'unsafe-inline'; default-src 'none'")
    );
  }

  #[test]
  fn test_csp_combines_repeated_headers_and_updates_every_policy() {
    let response = response_with_csp([
      HeaderValue::from_static("script-src 'self'; script-src-attr 'none'"),
      HeaderValue::from_static(
        "default-src https://app.example, img-src 'none', , script-src 'none'",
      ),
    ]);
    let result = inject_scripts_into_html(response, &make_scripts(&[SCRIPT]));
    assert_eq!(
      result
        .headers()
        .get_all(CONTENT_SECURITY_POLICY)
        .iter()
        .count(),
      1
    );
    assert_eq!(
      csp_header(&result),
      format!(
        "script-src 'self' {HASH}; script-src-attr 'none', default-src https://app.example; script-src https://app.example {HASH}, img-src 'none', script-src {HASH}"
      )
    );
  }

  #[test]
  fn test_csp_leaves_unrestricted_inline_scripts_alone() {
    for csp in [
      "script-src 'self' 'UNSAFE-INLINE'; script-src-attr 'none'",
      "default-src 'self' 'unsafe-inline'",
      "script-src-elem 'unsafe-inline'; img-src 'none'",
      "script-src 'unsafe-inline' 'unsafe-hashes'",
    ] {
      assert_eq!(run_csp(csp), csp);
    }
  }

  #[test]
  fn test_csp_authorizes_init_when_unsafe_inline_is_overridden() {
    for source in [
      "'strict-dynamic'",
      "'NoNcE-abc_-='",
      "'SHA256-YQ=='",
      "'sha-384-_w='",
      "'sha512-YWJj'",
    ] {
      let csp = format!("script-src 'self' 'unsafe-inline' {source}");
      assert_eq!(run_csp(&csp), format!("{csp} {HASH}"), "{source}");
    }
  }

  #[test]
  fn test_csp_ignores_malformed_nonce_and_hash_sources() {
    for source in [
      "'nonce-=='",
      "'nonce-abc!'",
      "'nonce-missing-quote",
      "'sha256-abc!def'",
      "'sha256-AAAA=='",
      "'sha256-A'",
    ] {
      let csp = format!("script-src 'unsafe-inline' {source}");
      assert_eq!(run_csp(&csp), csp, "{source}");
    }
  }

  #[test]
  fn test_csp_handles_blank_policies_and_unknown_directives() {
    assert_eq!(run_csp(""), "");
    assert_eq!(run_csp(" ; , ; ;, "), "");
    let csp =
      "script-src-attr 'none'; script-src-invalid 'none'; script-src='none'; img-src 'none'";
    assert_eq!(run_csp(csp), csp);
  }

  #[test]
  fn test_csp_preserves_valid_directives_in_opaque_headers() {
    let response = response_with_csp([
      HeaderValue::from_bytes(b"default-src 'self'; report-uri /\xff, img-src 'none'").unwrap(),
      HeaderValue::from_static("frame-ancestors 'none'"),
    ]);
    let result = inject_scripts_into_html(response, &make_scripts(&[SCRIPT]));
    assert_eq!(
      result
        .headers()
        .get_all(CONTENT_SECURITY_POLICY)
        .iter()
        .count(),
      1
    );
    assert_eq!(
      csp_header(&result),
      format!(
        "default-src 'self'; script-src 'self' {HASH}, img-src 'none', frame-ancestors 'none'"
      )
    );
  }

  #[test]
  fn test_csp_applies_a_fresh_nonce_to_every_script_when_unsafe_hashes_are_active() {
    let run = || {
      let response = response_with_csp([
        HeaderValue::from_static("default-src 'self' 'unsafe-hashes' 'sha256-YQ=='"),
        HeaderValue::from_static(
          "script-src 'none'; script-src-elem 'self'; script-src-attr 'none'",
        ),
      ]);
      inject_scripts_into_html(response, &make_scripts(&[SCRIPT, "console.log('second');"]))
    };
    let result = run();
    let html = std::str::from_utf8(result.body()).unwrap();
    let (_, rest) = html.split_once("<script nonce=\"").expect("script nonce");
    let (nonce, _) = rest.split_once('"').unwrap();
    assert_eq!(BASE64_STANDARD.decode(nonce).unwrap().len(), 16);
    assert!(html.contains(&format!(
      "<script nonce=\"{nonce}\">{SCRIPT}</script><script nonce=\"{nonce}\">console.log('second');</script>"
    )));
    assert_eq!(
      csp_header(&result),
      format!(
        "default-src 'self' 'unsafe-hashes' 'sha256-YQ=='; script-src 'self' 'unsafe-hashes' 'sha256-YQ==' 'nonce-{nonce}', script-src 'nonce-{nonce}'; script-src-elem 'self' 'nonce-{nonce}'; script-src-attr 'none'"
      )
    );
    assert!(!csp_header(&run()).contains(nonce));
  }

  #[test]
  fn test_csp_keeps_all_policies_when_nonce_generation_fails() {
    let unsafe_hashes = "script-src 'self' 'unsafe-hashes'";
    let other_policy = "default-src 'none'";
    let mut response = response_with_csp([
      HeaderValue::from_static(unsafe_hashes),
      HeaderValue::from_static(other_policy),
    ]);

    let nonce = update_csp(response.headers_mut(), &make_scripts(&[SCRIPT]), || None);

    assert_eq!(nonce, None);
    assert_eq!(
      response
        .headers()
        .get_all(CONTENT_SECURITY_POLICY)
        .iter()
        .count(),
      1
    );
    assert_eq!(
      csp_header(&response),
      format!("{unsafe_hashes}, {other_policy}")
    );
  }

  #[test]
  fn test_csp_uses_a_nonce_for_unsafe_hashes_in_script_src_elem() {
    let csp = "script-src-elem 'unsafe-hashes'; script-src-attr 'none'";
    let result = inject_scripts_into_html(
      response_with_csp([HeaderValue::from_static(csp)]),
      &make_scripts(&[SCRIPT]),
    );
    let html = std::str::from_utf8(result.body()).unwrap();
    let (_, rest) = html.split_once("<script nonce=\"").expect("script nonce");
    let (nonce, _) = rest.split_once('"').unwrap();
    assert_eq!(
      csp_header(&result),
      format!("script-src-elem 'unsafe-hashes' 'nonce-{nonce}'; script-src-attr 'none'")
    );
  }

  #[test]
  fn test_csp_uses_hashes_when_unsafe_hashes_only_applies_to_attributes() {
    let result = inject_scripts_into_html(
      response_with_csp([HeaderValue::from_static(
        "script-src 'self'; script-src-attr 'unsafe-hashes' 'sha256-YQ=='",
      )]),
      &make_scripts(&[SCRIPT]),
    );
    assert_eq!(
      csp_header(&result),
      format!("script-src 'self' {HASH}; script-src-attr 'unsafe-hashes' 'sha256-YQ=='")
    );
    assert!(
      std::str::from_utf8(result.body())
        .unwrap()
        .contains(&format!("<script>{SCRIPT}</script>"))
    );
  }

  #[test]
  fn test_csp_authorizes_distinct_scripts_once_each() {
    let second_script = "console.log('second');";
    let second_hash = "'sha256-BrSRtaBdm6ykNYTzp1PjVWBKQ5XezJ0FZpmfQyHlUYs='";
    let existing = format!("script-src 'self' {HASH}");
    for csp in ["script-src 'self'", &existing] {
      let result = inject_scripts_into_html(
        response_with_csp([HeaderValue::from_str(csp).unwrap()]),
        &make_scripts(&[SCRIPT, second_script, SCRIPT]),
      );
      assert_eq!(csp_header(&result), format!("{existing} {second_hash}"));
    }
  }

  fn run_csp(csp: &str) -> String {
    let result = inject_scripts_into_html(
      response_with_csp([HeaderValue::from_str(csp).unwrap()]),
      &make_scripts(&[SCRIPT]),
    );
    csp_header(&result).to_owned()
  }

  fn csp_header<T>(response: &HttpResponse<T>) -> &str {
    response.headers()[CONTENT_SECURITY_POLICY]
      .to_str()
      .unwrap()
  }

  fn response_with_csp(
    headers: impl IntoIterator<Item = HeaderValue>,
  ) -> HttpResponse<Cow<'static, [u8]>> {
    let mut response = create_response("<html><head></head><body></body></html>", "text/html");
    for header in headers {
      response
        .headers_mut()
        .append(CONTENT_SECURITY_POLICY, header);
    }
    response
  }

  fn make_scripts(scripts: &[&str]) -> Vec<InitializationScript> {
    scripts
      .iter()
      .map(|script| InitializationScript {
        script: (*script).to_owned(),
        for_main_frame_only: true,
      })
      .collect()
  }

  fn create_response(body: &str, content_type: &'static str) -> HttpResponse<Cow<'static, [u8]>> {
    let mut response = HttpResponse::builder()
      .status(StatusCode::OK)
      .body(Cow::Owned(body.as_bytes().to_vec()))
      .unwrap();
    response
      .headers_mut()
      .insert(CONTENT_TYPE, HeaderValue::from_static(content_type));

    response
  }

  /// Helper function to create a response, inject scripts, and return the body as a string
  fn run(body: &str, content_type: &'static str, scripts: Vec<String>) -> String {
    let response = create_response(body, content_type);
    let scripts: Vec<InitializationScript> = scripts
      .into_iter()
      .map(|script| InitializationScript {
        script,
        for_main_frame_only: true,
      })
      .collect();
    let result = inject_scripts_into_html(response, &scripts);
    String::from_utf8_lossy(result.body()).to_string()
  }
}
