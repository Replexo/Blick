// Copyright (c) 2020-2022 Christopher Davis
// Copyright (c) 2023-2024 Sophie Herold
// Copyright (c) 2023 FineFindus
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

pub mod edit;
pub mod update_dialog;

pub(crate) mod audiobook_player;
pub(crate) mod book_reader;
pub(crate) mod comic_reader;
mod drag_overlay;
mod edit_window;
mod error_details;
mod image;
pub(crate) mod image_page;
mod image_view;
mod image_window;
mod motion_photo;
mod preferences;
mod print;
mod print_preview;
mod properties_view;
mod shrink_bin;
mod shy_bin;
mod sliding_view;
mod sphere_view;
mod text_layer;
mod thumbnail_strip;
pub(crate) mod edited_paintable;
pub(crate) mod gallery;
pub(crate) mod scrubber;
pub(crate) mod timeline;
pub(crate) mod video_editor;
pub(crate) mod video_player;
mod video_trimmer;
mod window;

pub use drag_overlay::LpDragOverlay;
pub use edit_window::LpEditWindow;
pub use error_details::LpErrorDetails;
pub use image::LpImage;
pub use image_page::LpImagePage;
pub use image_view::LpImageView;
pub use image_window::LpImageWindow;
pub use preferences::present as present_preferences;
pub use print::LpPrint;
pub use print_preview::LpPrintPreview;
pub use properties_view::LpPropertiesView;
pub use shrink_bin::LpShrinkBin;
pub use shy_bin::LpShyBin;
pub use sliding_view::LpSlidingView;
pub use text_layer::LpTextLayer;
pub use thumbnail_strip::LpThumbnailStrip;
pub use video_editor::LpVideoEditor;
pub use video_player::LpVideoPlayer;
pub use video_trimmer::LpVideoTrimmer;
pub use window::LpWindow;
