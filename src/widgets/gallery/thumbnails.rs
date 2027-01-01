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

//! Thumbnails: made, kept on disk and in memory

use super::*;

/// Thumbnails loaded at the same time
pub(super) fn parallel_thumbnails() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get().clamp(2, 4))
}

/// Whether a thumbnail of `path` newer than the file is saved, in Blick's
/// cache or for photos in the system's
pub(super) fn has_saved_thumbnail(path: &Path, video: bool) -> bool {
    let uri = gio::File::for_path(path).uri().to_string();
    let Some(modified) = std::fs::metadata(path).and_then(|m| m.modified()).ok() else {
        return true;
    };
    let mut candidates = vec![own_thumbnail(&uri, false), own_thumbnail(&uri, true)];
    if !video {
        let cache = glib::user_cache_dir().join("thumbnails");
        candidates.push(cache_file(&cache.join("large"), &uri));
        candidates.push(cache_file(&cache.join("normal"), &uri));
    }
    candidates.iter().any(|candidate| {
        std::fs::metadata(candidate).and_then(|m| m.modified()).is_ok_and(|saved| saved >= modified)
    })
}

/// Thumbnails from the system's thumbnail cache, else made and kept in
/// Blick's own cache
#[derive(Debug, Default)]
pub struct Thumbnails {
    /// Most recently used last; whether each was read at half size
    memory: RefCell<indexmap::IndexMap<PathBuf, (gdk::Texture, bool)>>,
    /// Larger thumbnails for big tiles, most recently used last
    sharp: RefCell<indexmap::IndexMap<PathBuf, gdk::Texture>>,
    sharp_bytes: Cell<usize>,
    sharp_pending: RefCell<HashSet<PathBuf>>,
    /// Thumbnails being loaded, with whoever waits for them as well
    pending: RefCell<HashMap<PathBuf, Vec<async_channel::Sender<Option<gdk::Texture>>>>>,
    running: Cell<usize>,
    waiting: RefCell<Vec<async_channel::Sender<()>>>,
    /// Bytes of pixels the thumbnails in memory hold
    memory_bytes: Cell<usize>,
}

/// Bytes of thumbnails kept in memory: about 250 photos at full size, a
/// thousand read at half size
pub(super) const MEMORY_LIMIT: usize = 48 * 1024 * 1024;
/// Longest side of a thumbnail read at half size, for tiles that small: a
/// quarter of the pixels to read, keep and draw
pub(super) const HALF_SIZE: i32 = THUMB_SIZE / 2;
/// Longest side of a thumbnail
pub(super) const THUMB_SIZE: i32 = 512;
/// Longest side of the larger thumbnails big tiles show, loaded only for them
pub(super) const SHARP_SIZE: i32 = 1024;
/// Bytes of larger thumbnails kept in memory
pub(super) const SHARP_LIMIT: usize = 64 * 1024 * 1024;
/// Longest side of a video's thumbnail: videos are wide, and a square tile
/// shows only the middle of the frame, so it needs more pixels to be sharp
pub(super) const VIDEO_THUMB_SIZE: i32 = 512;

/// Bytes of pixels `texture` holds in memory
pub(super) fn texture_bytes(texture: &gdk::Texture) -> usize {
    texture.width() as usize * texture.height() as usize * 4
}

impl Thumbnails {
    /// The one loader the gallery and the folder strip share, so they load
    /// a few at a time together and keep one set in memory
    pub fn shared() -> Rc<Self> {
        thread_local! {
            static SHARED: Rc<Thumbnails> = Rc::default();
        }
        SHARED.with(Rc::clone)
    }

    /// The thumbnail of `path` if it is in memory, else Blick's saved one;
    /// a small file, read at once
    pub fn cached(&self, path: &Path) -> Option<gdk::Texture> {
        if let Some((texture, false)) = self.memory.borrow().get(path) {
            return Some(texture.clone());
        }
        let uri = gio::File::for_path(path).uri().to_string();
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        [own_thumbnail(&uri, false), own_thumbnail(&uri, true)]
            .into_iter()
            .find_map(|candidate| {
                let saved = std::fs::metadata(&candidate).and_then(|m| m.modified()).ok()?;
                if modified.is_some_and(|modified| saved < modified) {
                    return None;
                }
                gdk::Texture::from_filename(&candidate).ok()
            })
    }

    /// The thumbnail of `path` if it is in memory, with `want` pixels on
    /// its longest side or more
    pub(super) fn in_memory(&self, path: &Path, want: i32) -> Option<gdk::Texture> {
        self.memory
            .borrow()
            .get(path)
            .filter(|(_, half)| !half || want <= HALF_SIZE)
            .map(|(texture, _)| texture.clone())
    }

    /// Whether no thumbnail is being made or waited for
    pub(super) fn idle(&self) -> bool {
        self.running.get() == 0 && self.waiting.borrow().is_empty()
    }

    /// Drops the thumbnail of `path`, after it changed
    pub(super) fn forget(&self, path: &Path) {
        if let Some((texture, _)) = self.memory.borrow_mut().shift_remove(path) {
            self.memory_bytes.set(self.memory_bytes.get().saturating_sub(texture_bytes(&texture)));
        }
        if let Some(texture) = self.sharp.borrow_mut().shift_remove(path) {
            self.sharp_bytes.set(self.sharp_bytes.get().saturating_sub(texture_bytes(&texture)));
        }
    }

    /// The larger thumbnail of `path`, for a big tile; none while another
    /// tile is already loading it
    pub(super) async fn sharp(&self, path: &Path) -> Option<gdk::Texture> {
        {
            let mut sharp = self.sharp.borrow_mut();
            if let Some(index) = sharp.get_index_of(path) {
                let last = sharp.len() - 1;
                sharp.move_index(index, last);
                return sharp.get_index(last).map(|(_, texture)| texture.clone());
            }
        }
        if !self.sharp_pending.borrow_mut().insert(path.to_path_buf()) {
            return None;
        }
        let texture = load_sized(path.to_path_buf(), SHARP_SIZE).await;
        self.sharp_pending.borrow_mut().remove(path);
        // Making one may read the whole photo, tens of megabytes the
        // allocator would otherwise keep
        crate::dynlib::trim_memory();
        let texture = texture?;
        let mut sharp = self.sharp.borrow_mut();
        let mut bytes = self.sharp_bytes.get() + texture_bytes(&texture);
        while bytes > SHARP_LIMIT
            && let Some((_, old)) = sharp.shift_remove_index(0)
        {
            bytes = bytes.saturating_sub(texture_bytes(&old));
        }
        if let Some(old) = sharp.insert(path.to_path_buf(), texture.clone()) {
            bytes = bytes.saturating_sub(texture_bytes(&old));
        }
        self.sharp_bytes.set(bytes);
        Some(texture)
    }

    /// The thumbnail of `path`, waited for in turn
    pub(super) async fn get(&self, path: &Path, alive: impl Fn() -> bool, want: i32) -> Option<gdk::Texture> {
        match self.fetch(path, alive, want).await {
            Fetch::Done(texture) => texture,
            Fetch::Skipped => None,
        }
    }

    /// The thumbnail of `path`, with `want` pixels on its longest side or
    /// more; skipped when `alive` says it is no longer needed by the time it
    /// is its turn
    pub(super) async fn fetch(&self, path: &Path, alive: impl Fn() -> bool, want: i32) -> Fetch {
        let half = want <= HALF_SIZE;
        {
            let mut memory = self.memory.borrow_mut();
            if let Some(index) = memory.get_index_of(path)
                && (half || !memory[index].1)
            {
                let last = memory.len() - 1;
                memory.move_index(index, last);
                return Fetch::Done(memory.get_index(last).map(|(_, (texture, _))| texture.clone()));
            }
        }
        // Already loading for another tile
        let receiver = self.pending.borrow_mut().get_mut(path).map(|waiters| {
            let (sender, receiver) = async_channel::bounded(1);
            waiters.push(sender);
            receiver
        });
        if let Some(receiver) = receiver {
            return Fetch::Done(receiver.recv().await.ok().flatten());
        }
        self.pending.borrow_mut().insert(path.to_path_buf(), Vec::new());

        // A few at a time, newest first, so the visible ones come quickly
        if self.running.get() >= parallel_thumbnails() {
            let (sender, receiver) = async_channel::bounded(1);
            self.waiting.borrow_mut().push(sender);
            let _ = receiver.recv().await;
        }
        let wanted = alive()
            || self
                .pending
                .borrow()
                .get(path)
                .is_some_and(|waiters| !waiters.is_empty());
        let texture = if wanted {
            self.running.set(self.running.get() + 1);
            let began = std::time::Instant::now();
            let texture = load_for(path.to_path_buf(), half).await;
            tracing::trace!(target: "blick::perf", "perf: thumb {:.1} ms", crate::perf::ms(began));
            self.running.set(self.running.get() - 1);
            Some(texture)
        } else {
            None
        };
        if self.running.get() < parallel_thumbnails() {
            let next = self.waiting.borrow_mut().pop();
            if let Some(next) = next {
                let _ = next.try_send(());
            }
        }

        let waiters = self.pending.borrow_mut().remove(path).unwrap_or_default();
        let Some(texture) = texture else {
            return Fetch::Skipped;
        };
        for waiter in waiters {
            let _ = waiter.try_send(texture.as_ref().map(|(texture, _)| texture.clone()));
        }
        let Some((texture, half)) = texture else {
            return Fetch::Done(None);
        };
        let mut memory = self.memory.borrow_mut();
        // The least recently used go first
        let mut bytes = self.memory_bytes.get() + texture_bytes(&texture);
        while bytes > MEMORY_LIMIT
            && let Some((_, (old, _))) = memory.shift_remove_index(0)
        {
            bytes = bytes.saturating_sub(texture_bytes(&old));
        }
        if let Some((old, _)) = memory.insert(path.to_path_buf(), (texture.clone(), half)) {
            bytes = bytes.saturating_sub(texture_bytes(&old));
        }
        self.memory_bytes.set(bytes);
        Fetch::Done(Some(texture))
    }
}

/// A thumbnail, or none as it was no longer wanted when its turn came
pub(super) enum Fetch {
    Done(Option<gdk::Texture>),
    Skipped,
}

pub(super) fn cache_file(dir: &Path, uri: &str) -> PathBuf {
    let hash = glib::compute_checksum_for_string(glib::ChecksumType::Md5, uri)
        .map(|x| x.to_string())
        .unwrap_or_default();
    dir.join(format!("{hash}.png"))
}

/// A thumbnail of `path` of 256 pixels, from a cache when it is newer than
/// the file, else made and kept in Blick's cache
pub async fn cached_thumbnail(path: PathBuf) -> Option<gdk::Texture> {
    Thumbnails::shared().get(&path, || true, HALF_SIZE).await
}

/// The poster of a film or show: a picture file beside it, one from the
/// internet, the cover inside the video file, or else the brightest of a few
/// frames; kept in a cache
pub(super) async fn poster(video: PathBuf, title: String, duration: Option<u32>, show: bool) -> Option<gdk::Texture> {
    let file = gio::File::for_path(&video);
    let key = format!("{}{}", file.uri(), if show { "#show" } else { "" });
    // A new folder: the old one kept black frames for posters
    let cached = cache_file(&glib::user_cache_dir().join("blick").join("posters-2"), &key);
    // A film on a server has its poster there
    if crate::cloud::is_missing(&video) && !cached.is_file() {
        let bytes = if show { crate::cloud::show_poster(&video).await } else { crate::cloud::preview(&video).await };
        if let Some(texture) = bytes.and_then(|bytes| gdk::Texture::from_bytes(&bytes).ok()) {
            let saved = texture.clone();
            gio::spawn_blocking(move || {
                if let Some(dir) = cached.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = saved.save_to_png(&cached);
            });
            return Some(texture);
        }
    }
    let source = video.clone();
    let target = cached.clone();
    let local = gio::spawn_blocking(move || {
        if let Ok(texture) = gdk::Texture::from_filename(&target) {
            return Some(texture);
        }
        library::poster_files(&source, show)
            .into_iter()
            .find(|candidate| candidate.is_file())
            .and_then(|candidate| gdk::Texture::from_filename(candidate).ok())
    })
    .await
    .ok()
    .flatten();
    if let Some(texture) = local {
        return Some(texture);
    }

    let online = if show {
        match crate::media_info::show(&title).await.and_then(|show| show.poster) {
            Some(url) => crate::media_info::image(&url).await,
            None => None,
        }
    } else {
        match crate::media_info::movie_poster(&title, library::movie_year(&video)).await {
            Some(url) => crate::media_info::image(&url).await,
            None => None,
        }
    };
    let texture = match online {
        Some(texture) => texture,
        None => {
            let source = video.clone();
            let embedded = gio::spawn_blocking(move || library::embedded_cover(&source))
                .await
                .ok()
                .flatten()
                .and_then(|bytes| gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok());
            match embedded {
                Some(texture) => texture,
                // A frame is not kept, so a poster found later replaces it
                None => return brightest_frame(&file, duration).await,
            }
        }
    };
    let saved = texture.clone();
    gio::spawn_blocking(move || {
        if let Some(dir) = cached.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = saved.save_to_png(&cached);
    });
    Some(texture)
}

/// Of frames a tenth, a quarter and a third of the way in, the brightest,
/// as the first minutes are often black titles
pub(super) async fn brightest_frame(file: &gio::File, duration: Option<u32>) -> Option<gdk::Texture> {
    let length = duration.unwrap_or(600).max(10);
    let mut best: Option<(f64, gdk::Texture)> = None;
    for part in [10, 4, 3] {
        let at = gst::ClockTime::from_seconds((length / part) as u64);
        let Ok(texture) = crate::widgets::video_player::video_frame(file, Some(at), 480).await else {
            continue;
        };
        let light = brightness(&texture);
        if best.as_ref().is_none_or(|(best, _)| light > *best) {
            best = Some((light, texture));
        }
        // Bright enough: no need to look further
        if light > 0.25 {
            break;
        }
    }
    best.map(|(_, texture)| texture)
}

/// How light `texture` is on average, from 0 to 1, from a sample of pixels
pub(super) fn brightness(texture: &gdk::Texture) -> f64 {
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    if width == 0 || height == 0 {
        return 0.;
    }
    let stride = width * 4;
    let mut pixels = vec![0; stride * height];
    texture.download(&mut pixels, stride);
    let mut total = 0.;
    let mut count = 0.;
    for y in (0..height).step_by(8) {
        for x in (0..width).step_by(8) {
            let i = y * stride + x * 4;
            total += (pixels[i] as f64 * 0.3 + pixels[i + 1] as f64 * 0.6 + pixels[i + 2] as f64 * 0.1) / 255.;
            count += 1.;
        }
    }
    total / count
}

/// A thumbnail through glycin, which reads every format in a sandbox
pub(super) async fn glycin_thumbnail(file: gio::File, size: i32) -> Option<gdk::Texture> {
    let mut image = crate::raw::loader(file).await.load().await.ok()?;
    image
        .specific_frame(glycin::FrameRequest::new().scale(size as u32, size as u32))
        .await
        .ok()
        .map(|frame| frame.texture())
}

/// A thumbnail of a JPEG or PNG photo made in this process: JPEGs are read
/// at a fraction of their size, so this is many times faster than a full
/// read, and needs a fraction of the memory
pub(super) async fn quick_thumbnail(path: PathBuf, size: i32) -> Option<gdk::Texture> {
    let heif = path.extension().is_some_and(|x| x.eq_ignore_ascii_case("heic") || x.eq_ignore_ascii_case("heif"));
    // The small copy inside a HEIC photo is too small for a large thumbnail
    if heif && size > THUMB_SIZE {
        return None;
    }
    let (bytes, width, height, stride, alpha) = gio::spawn_blocking(move || {
        let small = if heif { heif_thumbnail(&path) } else { small_jpeg(&path, size) };
        let pixbuf = match small {
            Some(pixbuf) => {
                let scale = (f64::from(size) / f64::from(pixbuf.width().max(pixbuf.height()))).min(1.);
                let w = ((f64::from(pixbuf.width()) * scale).round() as i32).max(1);
                let h = ((f64::from(pixbuf.height()) * scale).round() as i32).max(1);
                pixbuf.scale_simple(w, h, gtk::gdk_pixbuf::InterpType::Bilinear)?
            }
            // A HEIC photo without a small copy is left to glycin
            None if heif => return None,
            None => {
                let pixbuf =
                    gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(&path, size, size, true).ok()?;
                pixbuf.apply_embedded_orientation().unwrap_or(pixbuf)
            }
        };
        Some((
            pixbuf.read_pixel_bytes(),
            pixbuf.width(),
            pixbuf.height(),
            pixbuf.rowstride() as usize,
            pixbuf.has_alpha(),
        ))
    })
    .await
    .ok()
    .flatten()?;
    let format = if alpha {
        gdk::MemoryFormat::R8g8b8a8
    } else {
        gdk::MemoryFormat::R8g8b8
    };
    Some(gdk::MemoryTexture::new(width, height, format, &bytes, stride).upcast())
}

/// A JPEG read at an eighth, a quarter or half its size where that is still
/// as large as the thumbnail, which is many times faster than reading all of
/// it, and needs a fraction of the memory; else read whole by zune-jpeg.
/// Then averaged down to between one and two times a thumbnail's size,
/// turned upright.
pub(super) fn small_jpeg(path: &Path, size: i32) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    if !path
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("jpg") || x.eq_ignore_ascii_case("jpeg"))
    {
        return None;
    }
    // Reading takes memory, a whole photo tens of megabytes: a few at a time
    static READING: (std::sync::Mutex<usize>, std::sync::Condvar) =
        (std::sync::Mutex::new(0), std::sync::Condvar::new());
    struct Turn;
    impl Drop for Turn {
        fn drop(&mut self) {
            *READING.0.lock().unwrap() -= 1;
            READING.1.notify_one();
        }
    }
    let _turn = {
        let mut reading = READING
            .1
            .wait_while(READING.0.lock().unwrap(), |reading| *reading >= parallel_thumbnails())
            .unwrap();
        *reading += 1;
        Turn
    };
    let (pixels, width, height, exif) = match scaled_jpeg(path, size) {
        Some(read) => read,
        None => whole_jpeg(path)?,
    };
    // Each block of step × step pixels becomes one
    let mut step = 1;
    while width.max(height) / (step * 2) >= size as usize {
        step *= 2;
    }
    let (w, h) = (width / step, height / step);
    let mut small = vec![0_u8; w * h * 3];
    let mut sums = vec![0_u32; w * 3];
    for y in 0..h {
        sums.fill(0);
        for row in y * step..(y + 1) * step {
            let line = &pixels[row * width * 3..][..w * step * 3];
            for (x, block) in line.chunks_exact(step * 3).enumerate() {
                for pixel in block.chunks_exact(3) {
                    sums[x * 3] += u32::from(pixel[0]);
                    sums[x * 3 + 1] += u32::from(pixel[1]);
                    sums[x * 3 + 2] += u32::from(pixel[2]);
                }
            }
        }
        let count = (step * step) as u32;
        for (out, sum) in small[y * w * 3..][..w * 3].iter_mut().zip(&sums) {
            *out = (sum / count) as u8;
        }
    }
    drop(pixels);
    let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_bytes(
        &glib::Bytes::from_owned(small),
        gtk::gdk_pixbuf::Colorspace::Rgb,
        false,
        8,
        w as i32,
        h as i32,
        w as i32 * 3,
    );
    if let Some(orientation) = exif.as_deref().and_then(exif_orientation) {
        pixbuf.set_option("orientation", &orientation.to_string());
    }
    Some(pixbuf.apply_embedded_orientation().unwrap_or(pixbuf))
}

/// RGB pixels, width, height and EXIF data of a JPEG read by jpeg-decoder
/// at the smallest scale that still has `size` pixels on its longest side
fn scaled_jpeg(path: &Path, size: i32) -> Option<(Vec<u8>, usize, usize, Option<Vec<u8>>)> {
    let file = std::fs::File::open(path).ok()?;
    let mut decoder = jpeg_decoder::Decoder::new(std::io::BufReader::new(file));
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let longest = f64::from(info.width.max(info.height).max(1));
    let side = |length: u16| ((f64::from(length) / longest * f64::from(size)).ceil() as u16).max(1);
    decoder.scale(side(info.width), side(info.height)).ok()?;
    let pixels = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (usize::from(info.width), usize::from(info.height));
    let pixels = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => pixels,
        jpeg_decoder::PixelFormat::L8 => pixels.iter().flat_map(|grey| [*grey; 3]).collect(),
        // Rare: printing presses' colours and 16-bit greys
        _ => return None,
    };
    if pixels.len() < width * height * 3 {
        return None;
    }
    Some((pixels, width, height, decoder.exif_data().map(<[u8]>::to_vec)))
}

/// The same, read whole by zune-jpeg, for the JPEGs jpeg-decoder cannot read
fn whole_jpeg(path: &Path) -> Option<(Vec<u8>, usize, usize, Option<Vec<u8>>)> {
    let data = std::fs::read(path).ok()?;
    let options = zune_core::options::DecoderOptions::default()
        .jpeg_set_out_colorspace(zune_core::colorspace::ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(zune_core::bytestream::ZCursor::new(&data), options);
    let pixels = decoder.decode().ok()?;
    let (width, height) = decoder.dimensions()?;
    if pixels.len() < width * height * 3 {
        return None;
    }
    let exif = decoder.exif().map(|exif| exif.to_vec());
    Some((pixels, width, height, exif))
}

/// The small copy that phones and cameras keep inside a HEIC photo, read
/// with libheif: a fraction of the time of reading the whole photo. None
/// when there is none, or it is too small for a sharp thumbnail.
pub(super) fn heif_thumbnail(path: &Path) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};
    static LIBHEIF: std::sync::LazyLock<LibHeif> = std::sync::LazyLock::new(LibHeif::new);
    let context = HeifContext::read_from_file(path.to_str()?).ok()?;
    let primary = context.primary_image_handle().ok()?;
    let mut ids = vec![0; primary.number_of_thumbnails()];
    let count = primary.thumbnail_ids(&mut ids);
    let thumbnail = ids[..count]
        .iter()
        .filter_map(|id| primary.thumbnail(*id).ok())
        .filter(|handle| handle.width().max(handle.height()) >= 200)
        .max_by_key(|handle| handle.width() * handle.height())?;
    // Turned as the photo is, by the rotation the file gives
    let image = LIBHEIF
        .decode(&thumbnail, ColorSpace::Rgb(RgbChroma::Rgb), None)
        .ok()?;
    let plane = image.planes().interleaved?;
    let (width, height) = (plane.width as usize, plane.height as usize);
    let rgb: Vec<u8> = (0..height)
        .flat_map(|y| plane.data[y * plane.stride..][..width * 3].iter().copied())
        .collect();
    Some(gtk::gdk_pixbuf::Pixbuf::from_bytes(
        &glib::Bytes::from_owned(rgb),
        gtk::gdk_pixbuf::Colorspace::Rgb,
        false,
        8,
        width as i32,
        height as i32,
        width as i32 * 3,
    ))
}

/// The orientation tag of EXIF data, 1 to 8
pub(super) fn exif_orientation(data: &[u8]) -> Option<u16> {
    let data = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
    let little = match data.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |i: usize| -> Option<u16> {
        let b: [u8; 2] = data.get(i..i + 2)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let u32_at = |i: usize| -> Option<u32> {
        let b: [u8; 4] = data.get(i..i + 4)?.try_into().ok()?;
        Some(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    };
    let ifd = u32_at(4)? as usize;
    let count = usize::from(u16_at(ifd)?);
    (0..count).find_map(|n| {
        let entry = ifd + 2 + n * 12;
        (u16_at(entry)? == 0x112).then(|| u16_at(entry + 8)).flatten()
    })
    .filter(|orientation| (1..=8).contains(orientation))
}

/// A thumbnail of `path`, from a cache when it is newer than the file
pub(super) async fn load(path: PathBuf) -> Option<gdk::Texture> {
    load_sized(path, THUMB_SIZE).await
}

/// As `load`; with `half`, Blick's own saved thumbnail is read at half its
/// size, for small tiles. Whether it was is given back.
pub(super) async fn load_for(path: PathBuf, half: bool) -> Option<(gdk::Texture, bool)> {
    if half {
        let saved = own_thumbnail(&gio::File::for_path(&path).uri(), false);
        let source = path.clone();
        let read = gio::spawn_blocking(move || {
            let modified = std::fs::metadata(&source).and_then(|m| m.modified()).ok();
            let cached = std::fs::metadata(&saved).and_then(|m| m.modified()).ok()?;
            if modified.is_some_and(|modified| cached < modified) {
                return None;
            }
            let (pixels, width, height, _) = scaled_jpeg(&saved, HALF_SIZE)?;
            Some((glib::Bytes::from_owned(pixels), width, height))
        })
        .await
        .ok()
        .flatten();
        if let Some((pixels, width, height)) = read {
            let texture =
                gdk::MemoryTexture::new(width as i32, height as i32, gdk::MemoryFormat::R8g8b8, &pixels, width * 3);
            return Some((texture.upcast(), true));
        }
    }
    load(path).await.map(|texture| (texture, false))
}

/// A thumbnail of `path` with a longest side of `size`: `THUMB_SIZE` or
/// `SHARP_SIZE`
pub(super) async fn load_sized(path: PathBuf, size: i32) -> Option<gdk::Texture> {
    let file = gio::File::for_path(&path);
    let uri = file.uri().to_string();
    let cache = glib::user_cache_dir();
    let own_png = own_thumbnail_sized(&uri, true, size);
    let mut candidates = vec![own_thumbnail_sized(&uri, false, size), own_png.clone()];
    // GNOME's thumbnails of videos have film-strip edges drawn on, so videos
    // use Blick's own frames only; and its comic covers keep their margins
    if !crate::widgets::image_page::is_video(&file) && library::shelf(&path).is_none() {
        // GNOME's own, at the same size or larger
        if size <= THUMB_SIZE {
            candidates.insert(0, cache_file(&cache.join("thumbnails").join("x-large"), &uri));
        }
        candidates.insert(1.min(candidates.len()), cache_file(&cache.join("thumbnails").join("xx-large"), &uri));
    }
    let source = path.clone();
    let found = gio::spawn_blocking(move || {
        let modified = std::fs::metadata(&source).and_then(|m| m.modified()).ok();
        candidates.into_iter().find_map(|candidate| {
            let cached = std::fs::metadata(&candidate).and_then(|m| m.modified()).ok()?;
            if modified.is_some_and(|modified| cached < modified) {
                return None;
            }
            gdk::Texture::from_filename(&candidate).ok().map(|texture| (candidate, texture))
        })
    })
    .await
    .ok()
    .flatten();
    if let Some((candidate, texture)) = found {
        // Older versions kept PNGs, and photos glycin read at full size
        if candidate == own_png {
            return Some(shrink_and_save(texture, uri, true, size).await);
        }
        return Some(texture);
    }

    // A cloud photo not downloaded: the server's preview
    if crate::cloud::is_missing(&path) {
        let bytes = crate::cloud::preview(&path).await?;
        let texture = match gdk::Texture::from_bytes(&bytes) {
            Ok(texture) => texture,
            Err(_) => glycin::Loader::new_bytes(bytes).load().await.ok()?.next_frame().await.ok()?.texture(),
        };
        return Some(shrink_and_save(texture, uri, false, size).await);
    }

    // A comic or book: its first page or cover
    if library::shelf(&path).is_some() {
        let source = path.clone();
        let bytes = gio::spawn_blocking(move || crate::book::cover(&source)).await.ok().flatten()?;
        let bytes = glib::Bytes::from_owned(bytes);
        let texture = match gdk::Texture::from_bytes(&bytes) {
            Ok(texture) => texture,
            Err(_) => glycin::Loader::new_bytes(bytes).load().await.ok()?.next_frame().await.ok()?.texture(),
        };
        let texture = trim_margin(texture).await;
        return Some(shrink_and_save(texture, uri, false, size).await);
    }

    let extension = path
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let video = crate::widgets::image_page::is_video(&file);
    let texture = if video {
        crate::widgets::video_player::video_frame(&file, None, VIDEO_THUMB_SIZE as u32).await.ok()?
    } else if matches!(extension.as_str(), "jpg" | "jpeg" | "png" | "heic" | "heif") {
        match quick_thumbnail(path.clone(), size).await {
            Some(texture) => texture,
            None => glycin_thumbnail(file, size).await?,
        }
    } else {
        glycin_thumbnail(file, size).await?
    };
    let size = if video { VIDEO_THUMB_SIZE } else { size };
    Some(shrink_and_save(texture, uri, false, size).await)
}

/// `texture` without the plain margin around it, as scanned covers have
pub(super) async fn trim_margin(texture: gdk::Texture) -> gdk::Texture {
    let (width, height) = (texture.width() as usize, texture.height() as usize);
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = downloader.download_bytes();
    let cut = gio::spawn_blocking(move || {
        let pixel = |x: usize, y: usize| &bytes[y * stride + x * 4..][..3];
        let margin = pixel(0, 0).to_vec();
        let plain = |p: &[u8]| p.iter().zip(&margin).all(|(a, b)| a.abs_diff(*b) <= 28);
        let row_plain = |y: usize| (0..width).step_by(3).all(|x| plain(pixel(x, y)));
        let column_plain = |x: usize| (0..height).step_by(3).all(|y| plain(pixel(x, y)));
        // At most a sixth of each side is margin
        let (most_x, most_y) = (width / 6, height / 6);
        let top = (0..most_y).take_while(|y| row_plain(*y)).count();
        let bottom = (0..most_y).take_while(|y| row_plain(height - 1 - y)).count();
        let left = (0..most_x).take_while(|x| column_plain(*x)).count();
        let right = (0..most_x).take_while(|x| column_plain(width - 1 - x)).count();
        if top + bottom + left + right == 0 {
            return None;
        }
        let (w, h) = (width - left - right, height - top - bottom);
        let mut out = Vec::with_capacity(w * h * 4);
        for y in top..top + h {
            out.extend_from_slice(&bytes[y * stride + left * 4..][..w * 4]);
        }
        Some((out, w, h))
    })
    .await
    .ok()
    .flatten();
    match cut {
        Some((out, w, h)) => gdk::MemoryTexture::new(
            w as i32,
            h as i32,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(out),
            w * 4,
        )
        .upcast(),
        None => texture,
    }
}

/// Blick's own cached thumbnail of `uri`: a JPEG, or a PNG when it has
/// see-through parts
pub(super) fn own_thumbnail(uri: &str, png: bool) -> PathBuf {
    own_thumbnail_sized(uri, png, THUMB_SIZE)
}

/// Where the JPEG thumbnail of the file at `path` is kept, if it is made
pub(super) fn thumbnail_file(path: &Path) -> PathBuf {
    own_thumbnail(&gio::File::for_path(path).uri(), false)
}

/// As `own_thumbnail`, for a thumbnail of `size`
pub(super) fn own_thumbnail_sized(uri: &str, png: bool, size: i32) -> PathBuf {
    // A new name, as older versions kept them smaller
    let key = if size > THUMB_SIZE { format!("{uri}#x-large") } else { format!("{uri}#large") };
    let path = cache_file(&glib::user_cache_dir().join("blick").join("thumbnails"), &key);
    if png { path } else { path.with_extension("jpg") }
}

/// `texture` made no larger than a thumbnail, as glycin may read a photo at
/// full size, and kept in Blick's cache: as a JPEG, a fraction of the size
/// of a PNG, unless it has see-through parts. `from_png` is set for a PNG
/// already in the cache, which is replaced only when that saves space.
pub(super) async fn shrink_and_save(texture: gdk::Texture, uri: String, from_png: bool, size: i32) -> gdk::Texture {
    let (width, height) = (texture.width(), texture.height());
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = downloader.download_bytes();
    let jpeg = own_thumbnail_sized(&uri, false, size);
    let png = own_thumbnail_sized(&uri, true, size);
    let small = gio::spawn_blocking(move || {
        use gtk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
        let alpha = bytes
            .chunks(stride)
            .any(|row| row[..width as usize * 4].chunks_exact(4).any(|pixel| pixel[3] < 255));
        let pixbuf = Pixbuf::from_bytes(&bytes, Colorspace::Rgb, true, 8, width, height, stride as i32);
        let scale = (f64::from(size) / f64::from(width.max(height))).min(1.);
        let shrunk = scale < 1.;
        let pixbuf = if shrunk {
            let w = ((f64::from(width) * scale).round() as i32).max(1);
            let h = ((f64::from(height) * scale).round() as i32).max(1);
            pixbuf.scale_simple(w, h, InterpType::Bilinear)?
        } else {
            pixbuf
        };
        if !(from_png && alpha && !shrunk) {
            if let Some(dir) = jpeg.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let saved = if alpha {
                pixbuf.savev(&png, "png", &[])
            } else {
                // gdk-pixbuf saves a JPEG with an alpha channel in grey
                let (w, h, stride) = (pixbuf.width() as usize, pixbuf.height() as usize, pixbuf.rowstride() as usize);
                let bytes = pixbuf.read_pixel_bytes();
                let rgb: Vec<u8> = (0..h)
                    .flat_map(|y| bytes[y * stride..][..w * 4].chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]))
                    .collect();
                Pixbuf::from_bytes(&glib::Bytes::from_owned(rgb), Colorspace::Rgb, false, 8, w as i32, h as i32, w as i32 * 3)
                    .savev(&jpeg, "jpeg", &[("quality", "85")])
            };
            if saved.is_ok() && !alpha {
                let _ = std::fs::remove_file(&png);
            }
        }
        shrunk.then(|| {
            (
                pixbuf.read_pixel_bytes(),
                pixbuf.width(),
                pixbuf.height(),
                pixbuf.rowstride() as usize,
            )
        })
    })
    .await
    .ok()
    .flatten();
    match small {
        Some((bytes, width, height, stride)) => {
            gdk::MemoryTexture::new(width, height, gdk::MemoryFormat::R8g8b8a8, &bytes, stride).upcast()
        }
        None => texture,
    }
}
