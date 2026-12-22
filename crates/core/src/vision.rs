//! Send a bounded image on the next inference only. Persist the file/clipboard
//! description in Rig history, never an inline data URI or raw pixels.
use super::*;
use image::{ImageFormat, ImageReader};
use std::io::Cursor;

pub(super) fn prepare(bytes: &[u8], mut edge: u32) -> Result<(String, String)> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(160 * 1024 * 1024);
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    reader.limits(limits);
    let original = reader.decode().context("Cannot decode image")?;
    loop {
        let small = if original.width().max(original.height()) > edge {
            original.thumbnail(edge, edge)
        } else {
            original.clone()
        };
        let mut buf = Cursor::new(Vec::new());
        small.write_to(&mut buf, ImageFormat::Png)?;
        if buf.get_ref().len() <= 950_000 || edge <= 256 {
            let label = format!(
                "{}×{} image · preview up to {}×{}",
                original.width(),
                original.height(),
                small.width(),
                small.height()
            );
            return Ok((label, STANDARD.encode(buf.into_inner())));
        }
        edge = edge * 3 / 4;
    }
}
impl Turn {
    pub(super) fn attach(&self, bytes: &[u8]) -> Result<String> {
        let (label, data) = prepare(bytes, 1024)?;
        let mut pending = self.images.lock().unwrap();
        ensure!(
            pending.len() < 4,
            "Read additional images on the next round"
        );
        pending.push(data);
        Ok(label)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn large_images_are_resized_before_encoding() {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(4096, 2048)
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let (_, data) = prepare(bytes.get_ref(), 1024).unwrap();
        let thumbnail = image::load_from_memory(&STANDARD.decode(data).unwrap()).unwrap();
        assert_eq!((thumbnail.width(), thumbnail.height()), (1024, 512));
        assert!(prepare(b"broken", 1024).is_err());
    }
}
