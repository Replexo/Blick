// Copyright (c) 2026 Replexo
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program.  If not, see <http://www.gnu.org/licenses/>.
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Saving edits that change pixels
//!
//! Crop, rotate and flip alone are saved through glycin's editor, which can
//! work losslessly. Pixel edits (adjustments) need the decoded image: it is
//! loaded with orientation applied, the geometric operations are replayed on
//! it, then the pixel edits are applied and the result is encoded again in
//! the original format.

use glycin::{MemoryFormat, MemoryFormatSelection, Operation, Operations};
use gufo::common::orientation::Rotation;
use image::RgbaImage;

use std::sync::Arc;

use super::adjust::Adjustments;
use super::geometry::Geometry;
use super::markup::{self, Shape};
use crate::deps::*;

/// Edits that need the image to be decoded and encoded again
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PixelEdits {
    /// Applied before the geometric operations
    pub geometry: Geometry,
    pub adjustments: Adjustments,
    pub markup: Arc<Vec<Shape>>,
    /// Factor to scale the image down by, as the last step
    pub resize: Option<f64>,
}

impl PixelEdits {
    pub fn is_empty(&self) -> bool {
        self.geometry.is_identity()
            && self.adjustments.is_identity()
            && self.markup.is_empty()
            && self.resize.is_none()
    }

    /// Applies the pixel edits to an image that already has the geometric
    /// `operations` applied to its `original_size`
    ///
    /// Markup is drawn after the adjustments, so its colours stay as picked.
    pub fn apply(
        &self,
        image: &mut RgbaImage,
        operations: Option<&Operations>,
        original_size: (u32, u32),
    ) -> anyhow::Result<()> {
        self.adjustments.apply_rgba8(image.as_mut());

        let original_size = (original_size.0 as f64, original_size.1 as f64);
        let (matrix, _) = markup::operations_matrix(operations, original_size);
        markup::flatten(image, &self.markup, matrix)?;

        if let Some(scale) = self.resize {
            let (width, height) = scaled_size(image.dimensions(), scale);
            if (width, height) != image.dimensions() {
                *image = resize(image, width, height);
            }
        }

        Ok(())
    }
}

/// Size after scaling `(width, height)` down by `scale`, at least one pixel
pub fn scaled_size((width, height): (u32, u32), scale: f64) -> (u32, u32) {
    (
        ((width as f64 * scale).round() as u32).clamp(1, width.max(1)),
        ((height as f64 * scale).round() as u32).clamp(1, height.max(1)),
    )
}

/// Scales with Lanczos filtering on premultiplied colours, so transparent
/// pixels don't bleed their hidden colour into the edges
fn resize(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    use image::imageops::{self, FilterType};

    // Without transparency there is nothing to bleed and 8 bit is enough
    if image.pixels().all(|pixel| pixel.0[3] == 255) {
        return imageops::resize(image, width, height, FilterType::Lanczos3);
    }

    let premultiplied = image::Rgba32FImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0.map(|c| c as f32 / 255.);
        image::Rgba([r * a, g * a, b * a, a])
    });
    let resized = imageops::resize(&premultiplied, width, height, FilterType::Lanczos3);
    drop(premultiplied);
    RgbaImage::from_fn(width, height, |x, y| {
        let [r, g, b, a] = resized.get_pixel(x, y).0;
        let a = a.clamp(0., 1.);
        let straight = |c: f32| {
            if a > 0. {
                ((c / a).clamp(0., 1.) * 255.).round() as u8
            } else {
                0
            }
        };
        image::Rgba([
            straight(r),
            straight(g),
            straight(b),
            (a * 255.).round() as u8,
        ])
    })
}

/// Loads `file`, applies `operations` and `edits` and returns the encoded
/// image in the file's original format, or in `target_mime_type` if given
///
/// The colour profile and pixel density are kept when the format supports
/// them, and the EXIF data from JPEG to JPEG. Other metadata is not written.
/// The pixel work runs on a thread pool.
pub async fn render(
    file: gio::File,
    operations: Option<Operations>,
    edits: PixelEdits,
    target_mime_type: Option<glycin::MimeType>,
    cancellable: &gio::Cancellable,
) -> anyhow::Result<Vec<u8>> {
    let path = gio::prelude::FileExt::path(&file);
    // What is read of a RAW photo is the JPEG inside it: in the file's own
    // format there is nothing to give back, and a JPEG written over the RAW
    // file would lose the photo
    if target_mime_type.is_none() && path.as_deref().is_some_and(crate::raw::is_raw) {
        anyhow::bail!("RAW photos are not written over");
    }
    let mime_type = match target_mime_type.or_else(|| path.as_deref().and_then(common_mime_type)) {
        Some(mime_type) => mime_type,
        // Only reads the header, to know the format
        None => {
            let mut loader = crate::raw::loader(file.clone()).await;
            loader.cancellable(cancellable.clone());
            loader.load().await?.mime_type()
        }
    };

    let keep_icc_profile = supports_icc_profile(mime_type.clone()).await;
    let mut loader = crate::raw::loader(file).await;
    loader
        .accepted_memory_formats(MemoryFormatSelection::R8g8b8a8)
        .color_convert_icc_srgb(!keep_icc_profile)
        .cancellable(cancellable.clone());
    let mut image = loader.load().await?;
    let frame = image.next_frame().await?;

    if frame.memory_format() != MemoryFormat::R8g8b8a8 {
        anyhow::bail!("Unexpected memory format {:?}", frame.memory_format());
    }

    let details = frame.details();
    let icc_profile = details
        .color_icc_profile()
        .filter(|_| keep_icc_profile)
        .map(|x| x.to_vec());
    let pixel_density = details.pixel_density();

    let pixels = rgba_from_strided(
        frame.buf_slice(),
        frame.width(),
        frame.height(),
        frame.stride(),
    )?;
    drop(frame);
    drop(image);

    let (format, width, height, data) = gio::spawn_blocking(move || {
        let mut pixels = pixels;
        let original_size = pixels.dimensions();
        if !edits.geometry.is_identity() {
            pixels = edits.geometry.apply(&pixels);
        }
        if let Some(operations) = &operations {
            pixels = apply_operations(pixels, operations)?;
        }

        edits.apply(&mut pixels, operations.as_ref(), original_size)?;

        let (width, height) = pixels.dimensions();
        // glycin's conversion from RGBA to a format without alpha prefers grey
        // over RGB, so opaque images are handed over as RGB
        anyhow::Ok(if pixels.pixels().all(|pixel| pixel.0[3] == 255) {
            let rgb = image::DynamicImage::ImageRgba8(pixels).into_rgb8();
            (MemoryFormat::R8g8b8, width, height, rgb.into_raw())
        } else {
            (MemoryFormat::R8g8b8a8, width, height, pixels.into_raw())
        })
    })
    .await
    .map_err(|_| anyhow::anyhow!("Editing thread panicked"))??;

    let mut creator = glycin::Creator::new(mime_type).await?;
    creator.cancellable(cancellable.clone());
    // Ignored for formats without a quality setting
    let _ = creator.set_encoding_quality(92);
    let new_frame = creator.add_frame(width, height, format, data)?;
    if new_frame.set_color_icc_profile(icc_profile).is_err() {
        tracing::warn!("Colour profile not supported by encoder");
    }
    // Not all formats store a density
    let _ = new_frame.set_pixel_density(pixel_density);
    let encoded = creator.create().await?;

    let data = encoded.data_full();
    match path {
        Some(path) => gio::spawn_blocking(move || super::exif::carry_over(&path, data))
            .await
            .map_err(|_| anyhow::anyhow!("Copying the metadata panicked")),
        None => Ok(data),
    }
}

/// The format of the photo at `path` from its name, for the formats photos
/// mostly come in, which saves starting a reader in its sandbox just to ask
fn common_mime_type(path: &std::path::Path) -> Option<glycin::MimeType> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime_type = match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        _ => return None,
    };
    // Only when the file really is one: a PNG may be called .jpg
    let start = std::fs::File::open(path).ok().and_then(|mut file| {
        use std::io::Read;
        let mut start = [0_u8; 12];
        file.read_exact(&mut start).ok().map(|()| start)
    })?;
    let fits = match mime_type {
        "image/jpeg" => start.starts_with(&[0xff, 0xd8, 0xff]),
        "image/png" => start.starts_with(b"\x89PNG"),
        _ => start.starts_with(b"RIFF") && &start[8..12] == b"WEBP",
    };
    fits.then(|| glycin::MimeType::new(mime_type.to_string()))
}

/// Whether glycin can write colour profiles for this format; asked once
/// for each format, as asking starts a writer in its sandbox
async fn supports_icc_profile(mime_type: glycin::MimeType) -> bool {
    static KNOWN: std::sync::Mutex<Vec<(String, bool)>> = std::sync::Mutex::new(Vec::new());
    let key = mime_type.to_string();
    if let Some((_, supported)) = KNOWN.lock().unwrap().iter().find(|(known, _)| *known == key) {
        return *supported;
    }
    let supported = match glycin::Creator::new(mime_type).await {
        Ok(mut creator) => creator
            .add_frame(1, 1, MemoryFormat::R8g8b8a8, vec![0; 4])
            .is_ok_and(|frame| frame.set_color_icc_profile(Some(vec![0])).is_ok()),
        Err(_) => false,
    };
    KNOWN.lock().unwrap().push((key, supported));
    supported
}

fn rgba_from_strided(
    buf: &[u8],
    width: u32,
    height: u32,
    stride: u32,
) -> anyhow::Result<RgbaImage> {
    let row_len = width as usize * 4;
    let stride = stride as usize;
    let mut data = Vec::with_capacity(row_len * height as usize);

    for row in 0..height as usize {
        let start = row * stride;
        let row_data = buf
            .get(start..start + row_len)
            .ok_or_else(|| anyhow::anyhow!("Frame buffer too small"))?;
        data.extend_from_slice(row_data);
    }

    RgbaImage::from_raw(width, height, data)
        .ok_or_else(|| anyhow::anyhow!("Invalid frame dimensions"))
}

/// Replays glycin's geometric operations on decoded pixels
///
/// Matches `editing::preview`: each operation works on the result of the
/// previous one and rotations are counter-clockwise.
pub fn apply_operations(
    mut image: RgbaImage,
    operations: &Operations,
) -> anyhow::Result<RgbaImage> {
    use image::imageops;

    for operation in operations.operations() {
        image = match operation {
            Operation::Clip((x, y, width, height)) => {
                let (image_width, image_height) = image.dimensions();
                if *width == 0
                    || *height == 0
                    || x.saturating_add(*width) > image_width
                    || y.saturating_add(*height) > image_height
                {
                    anyhow::bail!("Clip {operation:?} outside of {image_width}×{image_height}");
                }
                imageops::crop_imm(&image, *x, *y, *width, *height).to_image()
            }
            Operation::MirrorHorizontally => imageops::flip_horizontal(&image),
            Operation::MirrorVertically => imageops::flip_vertical(&image),
            Operation::Rotate(rotation) => match rotation {
                Rotation::_0 => image,
                Rotation::_90 => imageops::rotate270(&image),
                Rotation::_180 => imageops::rotate180(&image),
                Rotation::_270 => imageops::rotate90(&image),
            },
            unsupported => anyhow::bail!("Unsupported operation {unsupported:?}"),
        };
    }

    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 3×2 image where each pixel's red value is its index
    fn numbered() -> RgbaImage {
        RgbaImage::from_fn(3, 2, |x, y| image::Rgba([(y * 3 + x) as u8, 0, 0, 255]))
    }

    fn reds(image: &RgbaImage) -> Vec<u8> {
        image.pixels().map(|p| p.0[0]).collect()
    }

    fn run(operations: Vec<Operation>) -> RgbaImage {
        apply_operations(numbered(), &Operations::new(operations)).unwrap()
    }

    #[test]
    fn raw_files_are_never_written() {
        for name in ["a.NEF", "b.cr3", "c.dng"] {
            let file = gio::File::for_path(name);
            let result = glib::MainContext::new().block_on(render(file, None, PixelEdits::default(), None, &gio::Cancellable::new()));
            assert!(result.unwrap_err().to_string().contains("RAW"));
        }
    }

    #[test]
    fn clip() {
        let image = run(vec![Operation::Clip((1, 0, 2, 2))]);
        assert_eq!(image.dimensions(), (2, 2));
        assert_eq!(reds(&image), [1, 2, 4, 5]);
    }

    #[test]
    fn clip_outside_fails() {
        let result = apply_operations(
            numbered(),
            &Operations::new(vec![Operation::Clip((2, 0, 2, 2))]),
        );
        assert!(result.is_err());
        let result = apply_operations(
            numbered(),
            &Operations::new(vec![Operation::Clip((0, 0, 0, 2))]),
        );
        assert!(result.is_err());
    }

    #[test]
    fn mirror() {
        assert_eq!(
            reds(&run(vec![Operation::MirrorHorizontally])),
            [2, 1, 0, 5, 4, 3]
        );
        assert_eq!(
            reds(&run(vec![Operation::MirrorVertically])),
            [3, 4, 5, 0, 1, 2]
        );
    }

    #[test]
    fn rotate_counter_clockwise() {
        // 0 1 2      2 5
        // 3 4 5  ->  1 4
        //            0 3
        let image = run(vec![Operation::Rotate(Rotation::_90)]);
        assert_eq!(image.dimensions(), (2, 3));
        assert_eq!(reds(&image), [2, 5, 1, 4, 0, 3]);

        let image = run(vec![Operation::Rotate(Rotation::_270)]);
        assert_eq!(reds(&image), [3, 0, 4, 1, 5, 2]);

        let image = run(vec![Operation::Rotate(Rotation::_180)]);
        assert_eq!(reds(&image), [5, 4, 3, 2, 1, 0]);
    }

    #[test]
    fn clip_after_rotate_uses_rotated_coordinates() {
        let image = run(vec![
            Operation::Rotate(Rotation::_90),
            Operation::Clip((0, 1, 2, 2)),
        ]);
        assert_eq!(reds(&image), [1, 4, 0, 3]);
    }

    #[test]
    fn scaled_size_keeps_ratio_and_bounds() {
        assert_eq!(scaled_size((4000, 3000), 0.5), (2000, 1500));
        assert_eq!(scaled_size((4000, 3000), 1.), (4000, 3000));
        assert_eq!(scaled_size((4000, 3000), 0.), (1, 1));
        assert_eq!(scaled_size((3, 1000), 0.1), (1, 100));
        assert_eq!(scaled_size((4000, 3000), 2.), (4000, 3000));
    }

    #[test]
    fn resize_applies_last() {
        let edits = PixelEdits {
            resize: Some(0.5),
            ..Default::default()
        };
        let mut image = RgbaImage::from_pixel(40, 20, image::Rgba([10, 200, 30, 255]));
        edits.apply(&mut image, None, (40, 20)).unwrap();
        assert_eq!(image.dimensions(), (20, 10));
        assert_eq!(image.get_pixel(10, 5).0, [10, 200, 30, 255]);
    }

    #[test]
    fn resize_does_not_bleed_transparent_colour() {
        // Left half opaque white, right half transparent "red"
        let mut image = RgbaImage::from_fn(40, 20, |x, _| {
            if x < 20 {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([255, 0, 0, 0])
            }
        });
        image = resize(&image, 20, 10);
        let edge = image.get_pixel(9, 5).0;
        assert!(edge[1] > 240 && edge[2] > 240, "{edge:?}");
    }

    #[test]
    fn strided_rows() {
        // Two pixels per row plus 4 bytes of padding
        let buf = [
            1, 1, 1, 1, 2, 2, 2, 2, 0, 0, 0, 0, 3, 3, 3, 3, 4, 4, 4, 4, 0, 0, 0, 0,
        ];
        let image = rgba_from_strided(&buf, 2, 2, 12).unwrap();
        assert_eq!(reds(&image), [1, 2, 3, 4]);
        // The last row needs no padding, but all of its pixels
        assert!(rgba_from_strided(&buf[..20], 2, 2, 12).is_ok());
        assert!(rgba_from_strided(&buf[..19], 2, 2, 12).is_err());
    }
}
