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

//! Copying, moving and exporting files

use super::*;

/// Copies of `paths` in `folder`, scaled so their longest side is at most
/// `longest` pixels; returns how many were saved. A few are made at a
/// time (two: a large photo takes a hundred megabytes while it is made),
/// and files are copied away from the window, so it stays quick.
pub(super) async fn export(paths: &[PathBuf], folder: &Path, longest: Option<f64>) -> u32 {
    let queue = Rc::new(RefCell::new(paths.to_vec().into_iter()));
    // Names are taken in turn, so two photos called alike get two names
    let taken = Rc::new(RefCell::new(HashSet::new()));
    let workers: Vec<_> = (0..thumbnails::parallel_thumbnails().min(2))
        .map(|_| {
            let (queue, taken, folder) = (queue.clone(), taken.clone(), folder.to_path_buf());
            glib::spawn_future_local(async move {
                let mut done = 0;
                loop {
                    let next = queue.borrow_mut().next();
                    let Some(path) = next else { break };
                    let target = free_target_besides(&path, &folder, &taken.borrow());
                    taken.borrow_mut().insert(target.clone());
                    if export_one(path, target, longest).await {
                        done += 1;
                    }
                }
                done
            })
        })
        .collect();
    let mut done = 0;
    for worker in workers {
        done += worker.await.unwrap_or(0);
    }
    done
}

/// One copy of `path` at `target`, scaled to `longest` when it is larger
async fn export_one(path: PathBuf, target: PathBuf, longest: Option<f64>) -> bool {
    let copy = |path: PathBuf, target: PathBuf| async move {
        gio::spawn_blocking(move || std::fs::copy(path, target).is_ok()).await.unwrap_or(false)
    };
    let Some(longest) = longest else {
        return copy(path, target).await;
    };
    // The size from the header, read here; else from glycin
    let source = path.clone();
    let side = match gio::spawn_blocking(move || {
        gtk::gdk_pixbuf::Pixbuf::file_info(&source).map(|(_, width, height)| f64::from(width.max(height)))
    })
    .await
    .ok()
    .flatten()
    {
        Some(side) => side,
        None => {
            let Ok(image) = crate::raw::loader(gio::File::for_path(&path)).await.load().await else {
                return false;
            };
            let details = image.details();
            f64::from(details.width().max(details.height()))
        }
    };
    if side <= longest {
        return copy(path, target).await;
    }
    let edits = crate::editing::render::PixelEdits { resize: Some(longest / side), ..Default::default() };
    match crate::editing::render::render(gio::File::for_path(&path), None, edits, None, &gio::Cancellable::new()).await {
        Ok(bytes) => gio::spawn_blocking(move || std::fs::write(&target, bytes).is_ok()).await.unwrap_or(false),
        Err(_) => false,
    }
}

pub(super) fn hash_code(salt: &str, code: &str) -> String {
    glib::compute_checksum_for_string(glib::ChecksumType::Sha256, format!("{salt}{code}"))
        .map(|x| x.to_string())
        .unwrap_or_default()
}

pub(super) fn check_code(stored: &str, code: &str) -> bool {
    stored
        .split_once(':')
        .is_some_and(|(salt, hash)| hash_code(salt, code) == hash)
}

/// A free name for `path` in the folder `dir`
pub(super) fn free_target(path: &Path, dir: &Path) -> PathBuf {
    free_target_besides(path, dir, &HashSet::new())
}

/// A free name for `path` in the folder `dir`, and not one of `taken`
fn free_target_besides(path: &Path, dir: &Path, taken: &HashSet<PathBuf>) -> PathBuf {
    let mut target = dir.join(path.file_name().unwrap_or_default());
    let mut n = 2;
    while target.exists() || taken.contains(&target) {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let extension = path
            .extension()
            .map(|x| format!(".{}", x.to_string_lossy()))
            .unwrap_or_default();
        target = dir.join(format!("{stem} ({n}){extension}"));
        n += 1;
    }
    target
}

pub(super) fn copy_into(path: &Path, album: &Path) -> std::io::Result<()> {
    std::fs::copy(path, free_target(path, album)).map(|_| ())
}

/// Moves `path` into the folder `album`, keeping its name unless taken, and
/// returns where it went; a file already in the album stays
pub(super) fn move_into(path: &Path, album: &Path) -> std::io::Result<PathBuf> {
    if path.parent() == Some(album) {
        return Ok(path.to_path_buf());
    }
    let name = path.file_name().unwrap_or_default();
    let mut target = album.join(name);
    let mut n = 2;
    while target.exists() {
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let extension = path
            .extension()
            .map(|x| format!(".{}", x.to_string_lossy()))
            .unwrap_or_default();
        target = album.join(format!("{stem} ({n}){extension}"));
        n += 1;
    }
    if std::fs::rename(path, &target).is_err() {
        // Another disk: copy, then remove
        std::fs::copy(path, &target)?;
        std::fs::remove_file(path)?;
    }
    Ok(target)
}

/// Saves the photo at `path` with `adjustments`, the way the editor does:
/// the original is kept for reverting, and goes to the trash
pub(super) async fn adjust_file(path: &Path, adjustments: crate::editing::adjust::Adjustments) -> anyhow::Result<()> {
    use crate::widgets::edit_window::{is_document_portal_path, write_tmp_file};
    // The file itself, not a link to it
    let path = std::fs::canonicalize(path)?;
    let extension = path.extension().map(|x| x.to_string_lossy().to_lowercase()).unwrap_or_default();
    // Formats written as good as they are read; a motion photo would lose
    // its video
    if !matches!(extension.as_str(), "jpg" | "jpeg" | "png") || library::is_motion_photo(&path) {
        anyhow::bail!("Not a kind of photo that can be saved again");
    }
    let edits = crate::editing::render::PixelEdits { adjustments, ..Default::default() };
    let file = gio::File::for_path(&path);
    let data = crate::editing::render::render(file.clone(), None, edits, None, &gio::Cancellable::new()).await?;
    let target = path.clone();
    let keep = settings().boolean("keep-originals") && !is_document_portal_path(&path);
    let temp = gio::spawn_blocking(move || {
        if keep {
            library::keep_original(&target)?;
        }
        write_tmp_file(&target, &data)
    })
    .await
    .map_err(|_| anyhow::anyhow!("Writing the photo panicked"))??;
    // Without a trash the photo is left as it is
    if let Err(err) = file.trash_future(glib::Priority::DEFAULT).await {
        let _ = std::fs::remove_file(&temp);
        anyhow::bail!("The original could not go to the trash: {err}");
    }
    std::fs::rename(&temp, &path)?;
    Ok(())
}
