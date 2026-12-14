//! Files a browser cannot show as they are, shown as something it can.
//!
//! Browsers decode JPEG, PNG, GIF, WebP, AVIF, BMP, ICO and SVG themselves.
//! TIFF -- what scanners and many cameras write -- TGA, the PNM family and QOI
//! they do not; those are decoded here and sent on as PNG when the preview asks
//! (`?as=png`). Everything else is served untouched.
use crate::{ApiError, Result};
use axum::{
    body::Body,
    extract::Request,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use std::path::{Path, PathBuf};
use tower::ServiceExt;
use tower_http::services::ServeFile;

/// Formats decoded here for a preview, by extension.
const CONVERTIBLE: &[&str] = &["tif", "tiff", "tga", "pnm", "pbm", "pgm", "ppm", "qoi"];
/// Larger source files are not decoded for a preview; download is offered instead.
const MAX_CONVERT_BYTES: u64 = 200 * 1024 * 1024;

pub fn convertible(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| CONVERTIBLE.contains(&extension.to_ascii_lowercase().as_str()))
}

fn refused(status: StatusCode, message: String) -> ApiError {
    ApiError { status, message }
}

/// The image at `path` re-encoded as PNG.
pub fn to_png(path: &Path) -> Result<Vec<u8>> {
    let size = std::fs::metadata(path).map_err(ApiError::internal)?.len();
    if size > MAX_CONVERT_BYTES {
        return Err(refused(
            StatusCode::PAYLOAD_TOO_LARGE,
            "image is too large to convert for preview".into(),
        ));
    }
    let mut reader = image::ImageReader::open(path)
        .map_err(ApiError::internal)?
        .with_guessed_format()
        .map_err(ApiError::internal)?;
    // A small header can claim an enormous canvas; refuse that before allocating it.
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(1024 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|error| {
        refused(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            format!("cannot decode this image: {error}"),
        )
    })?;
    let mut out = std::io::Cursor::new(Vec::new());
    decoded
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(ApiError::internal)?;
    Ok(out.into_inner())
}

/// Serves a file for preview: converted to PNG when asked and possible,
/// otherwise as it is (with ranges, so video and audio can seek). Either way
/// the response is sandboxed, so an SVG or HTML file runs nothing.
pub async fn serve(target: PathBuf, as_png: bool, request: Request) -> Result<Response> {
    let mut response = if as_png && convertible(&target) {
        let bytes = tokio::task::spawn_blocking(move || to_png(&target))
            .await
            .map_err(ApiError::internal)??;
        ([(header::CONTENT_TYPE, "image/png")], Body::from(bytes)).into_response()
    } else {
        ServeFile::new(target)
            .oneshot(request)
            .await
            .map_err(ApiError::internal)?
            .into_response()
    };
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("sandbox; default-src 'none'; style-src 'unsafe-inline'"),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tiff_becomes_a_png_and_other_formats_are_left_alone() {
        let dir = std::env::temp_dir().join(format!("tendly-media-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let tiff = dir.join("scan.TIFF");
        image::RgbImage::from_pixel(3, 2, image::Rgb([200, 10, 10]))
            .save_with_format(&tiff, image::ImageFormat::Tiff)
            .unwrap();
        assert!(convertible(&tiff));
        assert!(!convertible(&dir.join("photo.jpg")));
        let png = to_png(&tiff).unwrap();
        let decoded = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (3, 2));
        std::fs::write(dir.join("broken.tif"), b"not an image").unwrap();
        assert!(to_png(&dir.join("broken.tif")).is_err());
        std::fs::remove_dir_all(dir).ok();
    }

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tendly-media-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn get(target: &Path, range: Option<&str>) -> Response {
        let mut request = Request::builder().uri("/raw");
        if let Some(range) = range {
            request = request.header(header::RANGE, range);
        }
        serve(
            target.to_owned(),
            false,
            request.body(Body::empty()).unwrap(),
        )
        .await
        .unwrap()
    }

    fn header_of(response: &Response, name: header::HeaderName) -> &str {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
    }

    async fn body_of(response: Response) -> Vec<u8> {
        axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec()
    }

    #[tokio::test]
    async fn video_is_served_by_byte_range_so_it_can_start_and_seek() {
        let dir = scratch();
        let video = dir.join("clip.mp4");
        let bytes: Vec<u8> = (0..10_000u32).map(|index| (index % 251) as u8).collect();
        std::fs::write(&video, &bytes).unwrap();

        let whole = get(&video, None).await;
        assert_eq!(whole.status(), StatusCode::OK);
        assert_eq!(header_of(&whole, header::ACCEPT_RANGES), "bytes");
        assert_eq!(header_of(&whole, header::CONTENT_TYPE), "video/mp4");
        assert_eq!(header_of(&whole, header::CONTENT_LENGTH), "10000");
        assert_eq!(body_of(whole).await, bytes);

        let first = get(&video, Some("bytes=0-1023")).await;
        assert_eq!(first.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            header_of(&first, header::CONTENT_RANGE),
            "bytes 0-1023/10000"
        );
        assert_eq!(header_of(&first, header::CONTENT_LENGTH), "1024");
        assert_eq!(body_of(first).await, &bytes[..1024]);

        let rest = get(&video, Some("bytes=9000-")).await;
        assert_eq!(rest.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            header_of(&rest, header::CONTENT_RANGE),
            "bytes 9000-9999/10000"
        );
        assert_eq!(body_of(rest).await, &bytes[9000..]);

        let suffix = get(&video, Some("bytes=-500")).await;
        assert_eq!(suffix.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            header_of(&suffix, header::CONTENT_RANGE),
            "bytes 9500-9999/10000"
        );
        assert_eq!(body_of(suffix).await, &bytes[9500..]);

        // A range past the end, or one that is no range at all.
        for unsatisfiable in ["bytes=10000-", "bytes=20000-30000"] {
            let refused = get(&video, Some(unsatisfiable)).await;
            assert_eq!(
                refused.status(),
                StatusCode::RANGE_NOT_SATISFIABLE,
                "{unsatisfiable}"
            );
            assert_eq!(header_of(&refused, header::CONTENT_RANGE), "bytes */10000");
        }
        let malformed = get(&video, Some("bytes=abc")).await;
        assert_eq!(malformed.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn video_formats_are_named_for_the_browser() {
        let dir = scratch();
        for (name, kind) in [
            ("a.mp4", "video/mp4"),
            ("a.m4v", "video/x-m4v"),
            ("a.webm", "video/webm"),
            ("a.MOV", "video/quicktime"),
            ("a.mkv", "video/x-matroska"),
            ("a.ogv", "video/ogg"),
        ] {
            let target = dir.join(name);
            std::fs::write(&target, b"0123456789").unwrap();
            let response = get(&target, Some("bytes=0-0")).await;
            assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT, "{name}");
            assert_eq!(header_of(&response, header::CONTENT_TYPE), kind, "{name}");
        }
        std::fs::remove_dir_all(dir).ok();
    }

    /// A multi-megabyte file is answered by byte range and streamed in chunks,
    /// never buffered whole into a single `Bytes` payload. Kept to 4 MiB so
    /// platforms where `File::set_len` is not sparse (Windows NTFS) do not
    /// exhaust disk space.
    #[tokio::test]
    async fn a_huge_video_is_streamed_not_read_whole() {
        use futures_util::StreamExt;
        use std::io::{Seek, SeekFrom, Write};

        let dir = scratch();
        let video = dir.join("huge.mp4");
        let size: u64 = 4 * 1024 * 1024;
        let tail_bytes = [0xABu8; 1024];
        {
            let mut file = std::fs::File::create(&video).unwrap();
            file.write_all(b"HEAD").unwrap();
            file.seek(SeekFrom::Start(size - tail_bytes.len() as u64))
                .unwrap();
            file.write_all(&tail_bytes).unwrap();
        }

        let tail = get(&video, Some("bytes=-1024")).await;
        assert_eq!(tail.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            header_of(&tail, header::CONTENT_RANGE),
            format!("bytes {}-{}/{size}", size - 1024, size - 1)
        );
        assert_eq!(header_of(&tail, header::CONTENT_LENGTH), "1024");
        assert_eq!(body_of(tail).await, tail_bytes);

        let whole = get(&video, None).await;
        assert_eq!(whole.status(), StatusCode::OK);
        assert_eq!(header_of(&whole, header::CONTENT_LENGTH), size.to_string());
        // The body arrives as a stream of chunks rather than one whole buffer.
        let mut stream = whole.into_body().into_data_stream();
        let first = stream.next().await.unwrap().unwrap();
        assert!(
            !first.is_empty() && first.len() <= 1024 * 1024 && (first.len() as u64) < size,
            "{}",
            first.len()
        );
        assert!(first.starts_with(b"HEAD"));
        let second = stream.next().await.unwrap().unwrap();
        assert!(
            !second.is_empty() && ((first.len() + second.len()) as u64) < size,
            "{} + {}",
            first.len(),
            second.len()
        );
        drop(stream);
        std::fs::remove_dir_all(dir).ok();
    }
}
