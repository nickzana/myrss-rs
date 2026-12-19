use super::{FetchResult, Fetcher};
use crate::{db::EntryImage, security::content::sanitize_images};
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Default)]
pub(super) struct ImageBudget {
    attempts: usize,
    elapsed: Duration,
}

impl Fetcher {
    pub(super) async fn cache_article(
        &self,
        pool: &SqlitePool,
        content: &mut Option<String>,
        summary: &mut Option<String>,
        base: &str,
        cover: Option<&str>,
        budget: &mut ImageBudget,
    ) -> Result<Vec<EntryImage>, sqlx::Error> {
        // Let ammonia parse attributes (including entities) in both passes.
        let sources = Arc::new(Mutex::new(Vec::new()));
        for html in [&*content, &*summary].into_iter().flatten() {
            let sources = sources.clone();
            sanitize_images(html, Some(base), true, move |src| {
                let mut urls = sources.lock().unwrap();
                if urls.len() < 12 && src.len() <= 4096 && !urls.iter().any(|url| url == src) {
                    urls.push(src.to_owned());
                }
                None
            });
        }
        let mut sources = Arc::into_inner(sources).unwrap().into_inner().unwrap();
        let cover = cover.filter(|url| sources.is_empty() && url.len() <= 4096);
        if let Some(url) = cover {
            sources.push(url.to_owned());
        }
        let mut paths = HashMap::new();
        let mut images = Vec::new();
        for src in sources {
            let key = format!("{:x}", Sha256::digest(src.as_bytes()));
            let cached: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM images WHERE key=?)")
                    .bind(&key)
                    .fetch_one(pool)
                    .await?;
            let download = if cached {
                None
            } else {
                // Refreshes share a lock. Bound the extra work even on slow or hostile feeds.
                let remaining = Duration::from_secs(10).saturating_sub(budget.elapsed);
                if remaining.is_zero() || budget.attempts >= 24 {
                    continue;
                }
                budget.attempts += 1;
                let start = tokio::time::Instant::now();
                let result = tokio::time::timeout(
                    remaining.min(Duration::from_secs(4)),
                    self.fetch_limited(&src, None, None, None, 2 * 1024 * 1024),
                )
                .await;
                budget.elapsed += start.elapsed();
                let Ok(Ok(FetchResult::Body {
                    bytes,
                    content_type,
                    ..
                })) = result
                else {
                    continue;
                };
                let Some(mime) = raster_mime(&content_type, &bytes) else {
                    continue;
                };
                Some((mime, bytes))
            };
            paths.insert(src, format!("/api/v1/images/{key}"));
            images.push(EntryImage { key, download });
        }
        let paths = Arc::new(paths);
        for html in [&mut *content, &mut *summary].into_iter().flatten() {
            let paths = paths.clone();
            *html = sanitize_images(html, Some(base), true, move |src| paths.get(src).cloned());
        }
        if let Some(path) = cover.and_then(|url| paths.get(url)) {
            let body = match content {
                Some(body) if !body.is_empty() => body,
                _ => summary.get_or_insert_with(String::new),
            };
            body.insert_str(0, &format!(r#"<figure><img src="{path}" alt=""></figure>"#));
        }
        Ok(images)
    }
}

fn raster_mime(content_type: &str, bytes: &[u8]) -> Option<&'static str> {
    match content_type
        .split(';')
        .next()?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "image/png" if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => Some("image/png"),
        "image/jpeg" if bytes.starts_with(b"\xff\xd8\xff") => Some("image/jpeg"),
        "image/gif" if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") => {
            Some("image/gif")
        }
        "image/webp" if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => {
            Some("image/webp")
        }
        "image/avif" if bytes.get(4..12) == Some(b"ftypavif") => Some("image/avif"),
        _ => None,
    }
}
