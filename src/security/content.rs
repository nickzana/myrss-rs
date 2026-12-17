use std::collections::HashSet;

pub fn sanitize_html(input: &str, base_url: Option<&str>, allow_remote_media: bool) -> String {
    sanitize_images(input, base_url, allow_remote_media, |src| {
        Some(src.to_owned())
    })
}

pub(crate) fn sanitize_images(
    input: &str,
    base_url: Option<&str>,
    allow_remote_media: bool,
    image: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
) -> String {
    let mut builder = ammonia::Builder::default();
    builder.tags(allowed_tags());
    builder.generic_attributes(["title", "lang", "dir"].into_iter().collect());
    builder.tag_attributes(
        [
            ("a", ["href", "title"].into_iter().collect()),
            (
                "img",
                ["src", "alt", "title", "width", "height"]
                    .into_iter()
                    .collect(),
            ),
            ("blockquote", ["cite"].into_iter().collect()),
            ("q", ["cite"].into_iter().collect()),
            ("time", ["datetime"].into_iter().collect()),
        ]
        .into_iter()
        .collect(),
    );
    builder.url_schemes(["http", "https", "mailto"].into_iter().collect());
    if !allow_remote_media {
        builder.rm_tags(["img", "picture", "source", "video", "audio"]);
    }
    builder.link_rel(Some("noopener noreferrer nofollow"));
    let base = base_url.and_then(|s| url::Url::parse(s).ok());
    builder.attribute_filter(move |tag, attr, value| {
        if attr == "src" && tag == "img" {
            if value.trim().is_empty() || value.starts_with('#') {
                return None;
            }
            let mut url = url::Url::options()
                .base_url(base.as_ref())
                .parse(value)
                .ok()?;
            if !matches!(url.scheme(), "http" | "https") {
                return None;
            }
            url.set_fragment(None);
            return image(url.as_str()).map(Into::into);
        }
        if attr == "href" && !value.starts_with('#') {
            if let Some(url) = base.as_ref().and_then(|base| base.join(value).ok()) {
                return matches!(url.scheme(), "http" | "https" | "mailto")
                    .then(|| url.to_string().into());
            }
        }
        Some(value.into())
    });
    builder.clean(input).to_string()
}

fn allowed_tags() -> HashSet<&'static str> {
    [
        "a",
        "abbr",
        "article",
        "aside",
        "b",
        "blockquote",
        "br",
        "caption",
        "cite",
        "code",
        "dd",
        "del",
        "details",
        "div",
        "dl",
        "dt",
        "em",
        "figcaption",
        "figure",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "hr",
        "i",
        "img",
        "ins",
        "kbd",
        "li",
        "mark",
        "ol",
        "p",
        "picture",
        "pre",
        "q",
        "s",
        "section",
        "small",
        "source",
        "span",
        "strong",
        "sub",
        "summary",
        "sup",
        "table",
        "tbody",
        "td",
        "tfoot",
        "th",
        "thead",
        "time",
        "tr",
        "u",
        "ul",
        "var",
    ]
    .into_iter()
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strips_active_content() {
        let out=sanitize_html("<p onclick=x>Hi<script>alert(1)</script><a href=\"javascript:x\">x</a><img src=\"https://e/x.png\">",None,false);
        assert!(
            !out.contains("script")
                && !out.contains("onclick")
                && !out.contains("javascript")
                && !out.contains("<img")
        );
    }
}
