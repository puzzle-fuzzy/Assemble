//! 检查入口 HTML 的静态资源引用，提示预览中可能出现的问题。
use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use assemble_protocol::sites::Inspection;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use percent_encoding::percent_decode_str;
use url::Url;

use super::archive::safe_path;
use crate::error::ApiError;

const MAX_HTML_BYTES: usize = 512 * 1024;
const MAX_REFERENCES: usize = 2_048;
const MAX_REFERENCE_BYTES: usize = 4_096;
const MOUNT: &str = "/assemble-static-inspection/";

pub(super) fn check(root: &Path) -> Result<Inspection, ApiError> {
    let mut bytes = Vec::new();
    File::open(root.join("index.html"))?
        .take((MAX_HTML_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > MAX_HTML_BYTES;
    bytes.truncate(MAX_HTML_BYTES);
    let html = match std::str::from_utf8(&bytes) {
        Ok(html) => html,
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).expect("validated UTF-8 prefix")
        }
        Err(_) => {
            return Ok(Inspection {
                skipped: true,
                ..Inspection::default()
            });
        }
    };
    let input = BufferQueue::default();
    input.push_back(html.into());
    let tokenizer = Tokenizer::new(Sink::default(), TokenizerOpts::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    let mut parsed = tokenizer.sink.0.into_inner();
    parsed.skipped |= truncated;
    Ok(inspect(root, parsed))
}

#[derive(Default)]
struct Parsed {
    references: Vec<String>,
    base_href: Option<String>,
    inline_script: Option<String>,
    in_template: u32,
    service_worker: bool,
    skipped: bool,
}

impl Parsed {
    fn push(&mut self, reference: &str) {
        let reference = reference.trim();
        if reference.is_empty()
            || reference.starts_with('#')
            || reference
                .get(..5)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
        {
            return;
        }
        if self.references.len() >= MAX_REFERENCES || reference.len() > MAX_REFERENCE_BYTES {
            self.skipped = true;
        } else {
            self.references.push(reference.to_owned());
        }
    }

    fn srcset(&mut self, mut value: &str) {
        while !value.is_empty() {
            let start = value.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
            let end = start
                .find(|c: char| c.is_ascii_whitespace())
                .unwrap_or(start.len());
            let (reference, rest) = start.split_at(end);
            if reference.ends_with(',') {
                self.push(reference.trim_end_matches(','));
                value = rest;
            } else {
                self.push(reference);
                value = rest.split_once(',').map_or("", |(_, tail)| tail);
            }
        }
    }

    fn finish_script(&mut self) {
        if let Some(script) = self.inline_script.take() {
            // 收集 tokenizer 返回的连续脚本文字，避免换行或分段漏掉明显的注册调用。
            let compact: String = script
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect();
            self.service_worker |= compact.contains("serviceWorker.register(");
        }
    }

    fn start(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        let name = &*tag.name;
        if name == "template" {
            self.in_template = self.in_template.saturating_add(1);
        }
        if self.in_template == 0 {
            self.references_in(tag);
        }
        // HTML tokenizer 由调用方设置原文状态，脚本字符串、注释与样式不能误报为标签。
        match name {
            "script" => TokenSinkResult::RawData(RawKind::ScriptData),
            "textarea" | "title" => TokenSinkResult::RawData(RawKind::Rcdata),
            "style" | "iframe" | "noembed" | "noscript" | "noframes" | "xmp" => {
                TokenSinkResult::RawData(RawKind::Rawtext)
            }
            "plaintext" => TokenSinkResult::Plaintext,
            _ => TokenSinkResult::Continue,
        }
    }

    fn references_in(&mut self, tag: &Tag) {
        match &*tag.name {
            "base" if self.base_href.is_none() => {
                if let Some(value) = attr(tag, "href") {
                    if value.len() > MAX_REFERENCE_BYTES {
                        self.skipped = true;
                    } else {
                        self.base_href = Some(value.trim().to_owned());
                    }
                }
            }
            "link" if attr(tag, "rel").is_some_and(resource_link) => {
                self.push(attr(tag, "href").unwrap_or_default());
            }
            "img" | "source" => {
                self.push(attr(tag, "src").unwrap_or_default());
                if let Some(value) = attr(tag, "srcset") {
                    self.srcset(value);
                }
            }
            "script" => {
                if let Some(value) = attr(tag, "src") {
                    self.push(value);
                } else if attr(tag, "type").is_none_or(script_type) {
                    self.inline_script = Some(String::new());
                }
            }
            "video" => {
                self.push(attr(tag, "src").unwrap_or_default());
                self.push(attr(tag, "poster").unwrap_or_default());
            }
            "audio" | "track" => self.push(attr(tag, "src").unwrap_or_default()),
            "input"
                if attr(tag, "type").is_some_and(|value| value.eq_ignore_ascii_case("image")) =>
            {
                self.push(attr(tag, "src").unwrap_or_default());
            }
            "image" | "use" => self.push(
                attr(tag, "href")
                    .or_else(|| attr(tag, "xlink:href"))
                    .unwrap_or_default(),
            ),
            _ => {}
        }
    }
}

fn attr<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|attribute| &*attribute.name.local == name)
        .map(|attribute| attribute.value.as_ref())
}

fn resource_link(value: &str) -> bool {
    const RESOURCE_RELS: [&str; 8] = [
        "stylesheet",
        "preload",
        "modulepreload",
        "icon",
        "apple-touch-icon",
        "mask-icon",
        "manifest",
        "prefetch",
    ];
    value.split_ascii_whitespace().any(|rel| {
        RESOURCE_RELS
            .iter()
            .any(|value| rel.eq_ignore_ascii_case(value))
    })
}

fn script_type(value: &str) -> bool {
    let value = value.trim();
    value.is_empty()
        || ["module", "text/javascript", "application/javascript"]
            .iter()
            .any(|kind| value.eq_ignore_ascii_case(kind))
}

#[derive(Default)]
struct Sink(RefCell<Parsed>);

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _line_number: u64) -> TokenSinkResult<()> {
        let mut parsed = self.0.borrow_mut();
        match token {
            Token::TagToken(tag) if tag.kind == TagKind::StartTag => return parsed.start(&tag),
            Token::TagToken(tag) if &*tag.name == "template" => {
                parsed.in_template = parsed.in_template.saturating_sub(1);
            }
            Token::TagToken(tag) if &*tag.name == "script" => parsed.finish_script(),
            Token::CharacterTokens(text) => {
                if let Some(script) = &mut parsed.inline_script {
                    script.push_str(&text);
                }
            }
            Token::EOFToken => parsed.finish_script(),
            _ => {}
        }
        TokenSinkResult::Continue
    }
}

fn inspect(root: &Path, parsed: Parsed) -> Inspection {
    // 使用一个不会访问网络的模拟来源和站点前缀。浏览器 URL 规则正确处理相对路径和查询参数。
    let origin =
        Url::parse(&format!("https://assemble.invalid{MOUNT}index.html")).expect("fixed URL");
    let base = parsed
        .base_href
        .as_deref()
        .and_then(|value| origin.join(value).ok())
        .filter(|url| !url.cannot_be_a_base())
        .unwrap_or_else(|| origin.clone());
    let mut inspection = Inspection {
        service_worker: parsed.service_worker,
        skipped: parsed.skipped,
        ..Inspection::default()
    };
    let mut seen = HashSet::new();
    for reference in parsed.references {
        let Ok(resource) = base.join(&reference) else {
            continue;
        };
        if resource.origin() != origin.origin() || !seen.insert(resource.path().to_owned()) {
            continue;
        }
        if reference.starts_with('/') || !resource.path().starts_with(MOUNT) {
            inspection.root_relative += 1;
        } else if !resource_exists(
            root,
            resource.path().strip_prefix(MOUNT).unwrap_or_default(),
        ) {
            inspection.missing += 1;
        }
    }
    inspection
}

fn resource_exists(root: &Path, relative: &str) -> bool {
    let directory_required = relative.ends_with('/');
    let relative = relative.strip_suffix('/').unwrap_or(relative);
    let mut path = String::new();
    if !relative.is_empty() {
        for segment in relative.split('/') {
            let Ok(decoded) = percent_decode_str(segment).decode_utf8() else {
                return false;
            };
            if decoded.contains('/') || !safe_path(&decoded) {
                return false;
            }
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(&decoded);
        }
        if !safe_path(&path) {
            return false;
        }
    }
    let path = root.join(path);
    fs::symlink_metadata(&path).is_ok_and(|metadata| {
        (!directory_required && metadata.is_file())
            || (metadata.is_dir()
                && fs::symlink_metadata(path.join("index.html")).is_ok_and(|index| index.is_file()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_root_references_and_missing_resources_without_following_links() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("assets")).unwrap();
        fs::write(dir.path().join("assets/封面.png"), "file data").unwrap();
        fs::write(dir.path().join("index.html"), r#"
          <link rel="stylesheet" href="/assets/site.css?v=2">
          <LINK REL=modulepreload HREF=assets/missing.js>
          <script defer src="assets/missing.js?v=1"></script>
          <img srcset="data:image/png;base64,abc 1x, assets/cover.png 2x" src=assets/%E5%B0%81%E9%9D%A2.png>
          <a href="/about">About</a><a href="unlinked.html">Another page</a>
          <link rel=canonical href="/public-page">
          <img src="//cdn.example.org/image.jpg"><script src="https://cdn.example.org/script.js"></script>
          <!-- <img src=not-an-image.png> -->
          <script>const message = '<img src=script-string.png>'; navigator.serviceWorker .register('/sw.js');</script>
          <template><img src=not-yet-loaded.png></template>
        "#).unwrap();
        assert_eq!(
            check(dir.path()).unwrap(),
            Inspection {
                root_relative: 1,
                missing: 2,
                service_worker: true,
                skipped: false
            }
        );
    }

    #[test]
    fn resolves_relative_base_and_scans_only_bounded_utf8_content() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("nested")).unwrap();
        fs::write(dir.path().join("nested/app.js"), "file data").unwrap();
        let index = dir.path().join("index.html");
        fs::write(
            &index,
            "<base href='./nested/'><script src='app.js'></script><img src='../../outside.png'>",
        )
        .unwrap();
        assert_eq!(
            check(dir.path()).unwrap(),
            Inspection {
                root_relative: 1,
                ..Inspection::default()
            }
        );
        let mut huge = b"<img src=missing.webp>".to_vec();
        huge.resize(MAX_HTML_BYTES - 1, b' ');
        huge.extend_from_slice("中".as_bytes());
        fs::write(&index, huge).unwrap();
        assert_eq!(
            check(dir.path()).unwrap(),
            Inspection {
                missing: 1,
                skipped: true,
                ..Inspection::default()
            }
        );
        fs::write(&index, [0xff, 0x00, 0xff]).unwrap();
        assert_eq!(
            check(dir.path()).unwrap(),
            Inspection {
                skipped: true,
                ..Inspection::default()
            }
        );
    }
}
