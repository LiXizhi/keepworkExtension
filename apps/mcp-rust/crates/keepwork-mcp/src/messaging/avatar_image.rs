//! Bounded raster downloads shared by personal and composed DingTalk portraits.
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, ImageFormat, ImageReader};
use std::{io::Cursor, sync::LazyLock, time::Duration};

pub(super) const MAX_INLINE: usize = 48 * 1024;
pub(super) const MAX_BYTES: usize = 256 * 1024;
const PREFIX: &str = "data:image/png;base64,";
static CDN: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"^https://static\.dingtalk\.com/media/[A-Za-z0-9_-]+_\d+_\d+\.(?:png|jpg)_80x80q90\.jpg$",
    )
    .unwrap()
});

pub(super) fn client() -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(4))
        .build()
        .ok()
}

pub(super) async fn download(client: &reqwest::Client, url: String) -> Option<Vec<u8>> {
    if url.len() > 512 || !CDN.is_match(&url) {
        return None;
    }
    let mut response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    if response
        .content_length()
        .is_some_and(|size| size > MAX_BYTES as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

pub(super) fn decode(bytes: Vec<u8>) -> Option<DynamicImage> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(reader.format(), Some(ImageFormat::Png | ImageFormat::Jpeg)) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(512);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(4 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

pub(super) fn encode(image: DynamicImage) -> Option<String> {
    if image.width() != 80 || image.height() != 80 {
        return None;
    }
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, ImageFormat::Png).ok()?;
    let encoded = format!("{PREFIX}{}", STANDARD.encode(output.into_inner()));
    (encoded.len() <= MAX_INLINE).then_some(encoded)
}

pub(super) fn valid_inline(value: &str) -> bool {
    if value.len() > MAX_INLINE {
        return false;
    }
    let Some(bytes) = value
        .strip_prefix(PREFIX)
        .and_then(|s| STANDARD.decode(s).ok())
    else {
        return false;
    };
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return false;
    }
    decode(bytes).is_some_and(|image| image.width() == 80 && image.height() == 80)
}

pub(super) fn normalize(bytes: Vec<u8>) -> Option<String> {
    encode(decode(bytes)?.resize_to_fill(80, 80, image::imageops::FilterType::Triangle))
}

pub(super) async fn from_cdn(url: String) -> Option<String> {
    let bytes = download(&client()?, url).await?;
    tokio::task::spawn_blocking(move || normalize(bytes))
        .await
        .ok()
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_jpeg_is_saved_as_a_small_self_contained_png() {
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(120, 200)
            .write_to(&mut bytes, ImageFormat::Jpeg)
            .unwrap();
        let png = normalize(bytes.into_inner()).unwrap();
        assert!(valid_inline(&png));
        assert!(png.len() < MAX_INLINE);
        assert!(!valid_inline(
            "https://static.dingtalk.com/media/a_80_80.jpg_80x80q90.jpg"
        ));
        assert!(!valid_inline("data:image/png;base64,iVBORw0KGgo="));
    }

    #[tokio::test]
    async fn rejects_arbitrary_hosts_redirect_parameters_and_non_raster_sources_without_network() {
        let client = client().unwrap();
        for url in [
            "http://127.0.0.1/avatar.png",
            "https://untrusted.example/photo.jpg",
            "https://static.dingtalk.com/media/a_80_80.jpg_80x80q90.jpg?redirect=http://127.0.0.1",
            "data:image/svg+xml;base64,AAAA",
        ] {
            assert!(download(&client, url.into()).await.is_none());
        }
    }
}
