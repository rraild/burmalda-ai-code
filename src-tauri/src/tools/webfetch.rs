use super::{Output, arg};
use anyhow::{Context, Result, bail, ensure};
use futures_util::StreamExt;
use regex::Regex;
use serde_json::Value;
use std::{sync::OnceLock, time::Duration};
use tokio_util::sync::CancellationToken;

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_CHARS: usize = 100_000;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid webfetch regex")
}

fn decode_entities(text: &str) -> String {
    let mut out = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'");
    static DEC: OnceLock<Regex> = OnceLock::new();
    let dec = DEC.get_or_init(|| regex(r"&#(x[0-9a-fA-F]+|\d+);"));
    out = dec
        .replace_all(&out, |caps: &regex::Captures| {
            let value = &caps[1];
            let code = if let Some(hex) = value.strip_prefix('x') {
                u32::from_str_radix(hex, 16).ok()
            } else {
                value.parse::<u32>().ok()
            };
            code.and_then(char::from_u32)
                .map(|c| c.to_string())
                .unwrap_or_default()
        })
        .into_owned();
    out.replace("&amp;", "&")
}

fn strip_ignored(html: &str) -> String {
    static BLOCKS: OnceLock<Regex> = OnceLock::new();
    let blocks = BLOCKS.get_or_init(|| {
        regex(
            r"(?is)<(?:script|style|noscript|svg|template|iframe)\b[^>]*>.*?</(?:script|style|noscript|svg|template|iframe)\s*>",
        )
    });
    let mut out = blocks.replace_all(html, " ").into_owned();
    static COMMENTS: OnceLock<Regex> = OnceLock::new();
    out = COMMENTS
        .get_or_init(|| regex(r"(?s)<!--.*?-->"))
        .replace_all(&out, " ")
        .into_owned();
    out
}

fn clean_text(text: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            if lines.last().is_some_and(|last| !last.is_empty()) {
                lines.push(String::new());
            }
        } else {
            lines.push(line);
        }
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

pub fn html_to_text(html: &str) -> String {
    let mut s = strip_ignored(html);
    static BLOCK: OnceLock<Regex> = OnceLock::new();
    let block = BLOCK.get_or_init(|| {
        regex(r"(?i)</?(p|div|section|article|header|footer|main|nav|aside|h[1-6]|li|ul|ol|tr|table|br|hr|blockquote|pre)\b[^>]*>")
    });
    s = block.replace_all(&s, "\n").into_owned();
    static TAGS: OnceLock<Regex> = OnceLock::new();
    s = TAGS
        .get_or_init(|| regex(r"(?s)<[^>]+>"))
        .replace_all(&s, "")
        .into_owned();
    clean_text(&decode_entities(&s))
}

pub fn html_to_markdown(html: &str) -> String {
    let mut s = strip_ignored(html);
    static TITLE: OnceLock<Regex> = OnceLock::new();
    let title = TITLE
        .get_or_init(|| regex(r"(?is)<title\b[^>]*>(.*?)</title\s*>"))
        .captures(&s)
        .map(|c| clean_text(&decode_entities(&c[1])))
        .filter(|t| !t.is_empty());
    let mut out = String::new();
    if let Some(title) = title {
        out.push_str("# ");
        out.push_str(title.split('\n').next().unwrap_or_default());
        out.push_str("\n\n");
    }
    // Fenced code blocks keep their line structure before general whitespace cleanup.
    static PRE: OnceLock<Regex> = OnceLock::new();
    let mut fences: Vec<String> = Vec::new();
    s = PRE
        .get_or_init(|| regex(r"(?is)<pre\b[^>]*>(?:<code\b[^>]*>)?(.*?)(?:</code\s*>)?</pre\s*>"))
        .replace_all(&s, |caps: &regex::Captures| {
            let code = tags_re().replace_all(&caps[1], "");
            fences.push(format!("```\n{}\n```", decode_entities(&code).trim()));
            format!("\n\nFENCE{}\n\n", fences.len() - 1)
        })
        .into_owned();
    static LINKS: OnceLock<Regex> = OnceLock::new();
    s = LINKS
        .get_or_init(|| regex(r#"(?is)<a\b[^>]*href\s*=\s*["']([^"']+)["'][^>]*>(.*?)</a\s*>"#))
        .replace_all(&s, |caps: &regex::Captures| {
            let text = clean_text(&tags_re().replace_all(&caps[2], ""));
            let href = caps[1].trim();
            if text.is_empty() {
                String::new()
            } else if href.is_empty() {
                text
            } else {
                format!("[{text}]({href})")
            }
        })
        .into_owned();
    static IMAGES: OnceLock<Regex> = OnceLock::new();
    s = IMAGES
        .get_or_init(|| regex(r#"(?is)<img\b[^>]*>"#))
        .replace_all(&s, |caps: &regex::Captures| {
            let tag = &caps[0];
            let attr = |name: &str| -> String {
                regex(&format!(r#"(?i){name}\s*=\s*["']([^"']*)["']"#))
                    .captures(tag)
                    .map(|c| c[1].to_owned())
                    .unwrap_or_default()
            };
            let alt = attr("alt");
            let src = attr("src");
            if src.is_empty() {
                String::new()
            } else {
                format!("![{alt}]({src})")
            }
        })
        .into_owned();
    for (tag, marker) in [("strong", "**"), ("b", "**"), ("em", "*"), ("i", "*")] {
        static PAIR: OnceLock<std::sync::Mutex<std::collections::HashMap<String, Regex>>> =
            OnceLock::new();
        let map = PAIR.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
        let mut map = map.lock().unwrap();
        let re = map
            .entry(tag.to_owned())
            .or_insert_with(|| regex(&format!(r"(?is)<{tag}\b[^>]*>(.*?)</{tag}\s*>")));
        s = re
            .replace_all(&s, |caps: &regex::Captures| {
                format!("{marker}{}{marker}", caps[1].trim())
            })
            .into_owned();
    }
    static INLINE_CODE: OnceLock<Regex> = OnceLock::new();
    s = INLINE_CODE
        .get_or_init(|| regex(r"(?is)<code\b[^>]*>(.*?)</code\s*>"))
        .replace_all(&s, |caps: &regex::Captures| {
            format!("`{}`", tags_re().replace_all(&caps[1], "").trim())
        })
        .into_owned();
    static HEADINGS: OnceLock<Regex> = OnceLock::new();
    let headings = HEADINGS.get_or_init(|| regex(r"(?is)<h([1-6])\b[^>]*>(.*?)</h[1-6]\s*>"));
    s = headings
        .replace_all(&s, |caps: &regex::Captures| {
            let level = caps[1].parse::<usize>().unwrap_or(1);
            let text = clean_text(&tags_re().replace_all(&caps[2], ""));
            format!("\n\n{} {}\n\n", "#".repeat(level), text)
        })
        .into_owned();
    static LIST_ITEM: OnceLock<Regex> = OnceLock::new();
    s = LIST_ITEM
        .get_or_init(|| regex(r"(?is)<li\b[^>]*>(.*?)</li\s*>"))
        .replace_all(&s, |caps: &regex::Captures| {
            let text = clean_text(&tags_re().replace_all(&caps[1], ""));
            format!("\n- {text}\n")
        })
        .into_owned();
    static BREAKS: OnceLock<Regex> = OnceLock::new();
    let breaks = BREAKS.get_or_init(|| {
        regex(r"(?i)</?(p|div|section|article|header|footer|main|nav|aside|ul|ol|tr|table|blockquote|br|hr)\b[^>]*>")
    });
    s = breaks.replace_all(&s, "\n").into_owned();
    s = tags_re().replace_all(&s, "").into_owned();
    let mut text = clean_text(&decode_entities(&s));
    for (i, fence) in fences.iter().enumerate() {
        text = text.replace(&format!("FENCE{i}"), fence);
    }
    if out.is_empty() {
        text
    } else if text.is_empty() {
        out.trim_end().to_owned()
    } else {
        format!("{}{text}", out.trim_end().to_owned() + "\n\n")
    }
}

fn tags_re() -> &'static Regex {
    static TAGS: OnceLock<Regex> = OnceLock::new();
    TAGS.get_or_init(|| regex(r"(?s)<[^>]+>"))
}

pub async fn run(args: &Value, stop: &CancellationToken) -> Result<Output> {
    let raw = arg(args, "url")?;
    let url = reqwest::Url::parse(raw).context("Некорректная ссылка")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "Можно открывать только адреса http и https без данных входа"
    );
    let format = args["format"].as_str().unwrap_or("markdown");
    ensure!(
        matches!(format, "text" | "markdown"),
        "Формат должен быть text или markdown"
    );
    let timeout = args["timeout_sec"].as_u64().unwrap_or(30).clamp(1, 120);
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::limited(5))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout))
        .user_agent("Mozilla/5.0 (compatible; BurmaldaAICode)")
        .build()
        .context("Не удалось подготовить HTTP-клиент")?;
    ensure!(!stop.is_cancelled(), "Операция отменена");
    let response = tokio::select! {
        biased;
        _ = stop.cancelled() => bail!("Операция отменена"),
        result = client.get(url).send() => result.context("Не удалось открыть страницу")?,
    };
    let status = response.status();
    ensure!(
        status.is_success(),
        "Сайт ответил кодом {}",
        status.as_u16()
    );
    let final_url = response.url().to_string();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/plain")
        .to_owned();
    ensure!(
        response
            .content_length()
            .is_none_or(|len| len <= MAX_BYTES as u64),
        "Ответ больше 2 МиБ"
    );
    let mut stream = response.bytes_stream();
    let mut bytes = Vec::new();
    loop {
        let chunk = tokio::select! {
            biased;
            _ = stop.cancelled() => bail!("Операция отменена"),
            chunk = stream.next() => chunk,
        };
        let Some(chunk) = chunk else { break };
        let chunk = chunk.context("Не удалось прочитать ответ")?;
        ensure!(bytes.len() + chunk.len() <= MAX_BYTES, "Ответ больше 2 МиБ");
        bytes.extend_from_slice(&chunk);
    }
    let body = String::from_utf8_lossy(&bytes);
    let trimmed = body.trim_start();
    let is_html = content_type.to_ascii_lowercase().contains("html")
        || trimmed.starts_with("<!doctype")
        || trimmed.starts_with("<!DOCTYPE")
        || trimmed.starts_with("<html")
        || trimmed.starts_with("<HTML");
    let converted = if !is_html {
        body.into_owned()
    } else if format == "text" {
        html_to_text(&body)
    } else {
        html_to_markdown(&body)
    };
    let mut content = converted.trim().to_owned();
    let mut truncated = false;
    if content.chars().count() > MAX_CHARS {
        content = content.chars().take(MAX_CHARS).collect();
        truncated = true;
    }
    let mut output = format!("URL: {final_url}\nТип: {content_type}\n\n{content}");
    if truncated {
        output.push_str("\n… содержимое обрезано до 100 000 символов");
    }
    Ok(Output {
        output,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn converts_html_to_markdown_and_text() {
        let html = r#"<!doctype html><html><head><title>Test &amp; Co</title><style>p{color:red}</style><script>alert(1)</script></head><body><h1>Hello</h1><p>Some <strong>bold</strong> and <a href="https://example.com/a">link</a>.</p><ul><li>One</li><li>Two</li></ul><pre><code>let x = 1 &lt; 2;</code></pre><img alt="pic" src="https://example.com/p.png"></body></html>"#;
        let md = html_to_markdown(html);
        assert!(md.starts_with("# Test & Co"), "{md}");
        assert!(md.contains("# Hello"), "{md}");
        assert!(md.contains("**bold**"), "{md}");
        assert!(md.contains("[link](https://example.com/a)"), "{md}");
        assert!(md.contains("- One"), "{md}");
        assert!(md.contains("```\nlet x = 1 < 2;\n```"), "{md}");
        assert!(md.contains("![pic](https://example.com/p.png)"), "{md}");
        assert!(!md.contains("alert"), "{md}");
        let text = html_to_text(html);
        assert!(text.contains("Some bold and link."), "{text}");
        assert!(!text.contains("<script"), "{text}");
        assert!(!text.contains("alert"), "{text}");
        assert!(!text.contains("color:red"), "{text}");
    }

    #[tokio::test]
    async fn fetches_local_page_with_limit_and_formats() {
        let app = axum::Router::new()
            .route(
                "/page",
                axum::routing::get(|| async {
                    axum::response::Html(
                        "<html><head><title>Local</title></head><body><h2>Title</h2><p>Body text</p></body></html>",
                    )
                }),
            )
            .route(
                "/big",
                axum::routing::get(|| async { "x".repeat(MAX_BYTES + 10) }),
            )
            .route("/plain", axum::routing::get(|| async { "hello\nworld" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let stop = CancellationToken::new();
        let md = run(&json!({"url": format!("http://{addr}/page")}), &stop)
            .await
            .unwrap();
        assert!(md.output.contains("## Title"), "{}", md.output);
        assert!(md.output.contains("Body text"), "{}", md.output);
        let text = run(
            &json!({"url": format!("http://{addr}/page"), "format": "text"}),
            &stop,
        )
        .await
        .unwrap();
        assert!(!text.output.contains("## Title"), "{}", text.output);
        assert!(text.output.contains("Body text"));
        let plain = run(
            &json!({"url": format!("http://{addr}/plain"), "format": "text"}),
            &stop,
        )
        .await
        .unwrap();
        assert!(plain.output.contains("hello\nworld"), "{}", plain.output);
        let big = run(&json!({"url": format!("http://{addr}/big")}), &stop)
            .await
            .unwrap_err()
            .to_string();
        assert!(big.contains("2 МиБ"), "{big}");
        for bad in [
            "file:///etc/passwd",
            "http://user:pass@example.com/",
            "ftp://x/",
        ] {
            assert!(run(&json!({"url": bad}), &stop).await.is_err(), "{bad}");
        }
        task.abort();
    }
}
