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

//! The photo tabs' edits drawn on video frames
//!
//! The Video tab's player and the trimmer's filmstrip show the crop,
//! straightening, colour adjustments and markup of the other tabs, as the
//! saved video will have them.

use std::sync::Arc;

use glycin::Operations;
use gtk::prelude::*;

use super::adjust::Adjustments;
use super::geometry::Geometry;
use super::markup::{self, Shape};
use crate::deps::*;

#[derive(Debug, Clone, Default)]
pub struct FrameView {
    pub operations: Option<Arc<Operations>>,
    pub geometry: Geometry,
    pub adjustments: Adjustments,
    pub markup: Arc<Vec<Shape>>,
    /// Size of the video's frames, which the edits are made for
    pub frame_size: (f64, f64),
}

impl FrameView {
    pub fn is_identity(&self) -> bool {
        self.operations
            .as_ref()
            .is_none_or(|operations| operations.operations().is_empty())
            && self.geometry.is_identity()
            && self.adjustments.is_identity()
            && self.markup.is_empty()
    }

    /// Size of an edited frame
    pub fn size(&self) -> (f64, f64) {
        let (_, size) = markup::operations_matrix(self.operations.as_deref(), self.frame_size);
        size
    }

    /// Draws `frame` with the edits into `width` × `height`
    pub fn snapshot(
        &self,
        frame: &impl IsA<gdk::Paintable>,
        snapshot: &gtk::Snapshot,
        width: f64,
        height: f64,
    ) {
        let (frame_width, frame_height) = self.frame_size;
        if self.is_identity() || frame_width < 1. || frame_height < 1. {
            frame.snapshot(snapshot, width, height);
            return;
        }

        // The frame at the size the edits are made for
        let unedited = gtk::Snapshot::new();
        frame.snapshot(&unedited, frame_width, frame_height);
        let Some(node) = unedited.to_node() else {
            return;
        };

        let edited = gtk::Snapshot::new();
        let pushed = super::adjust::push_preview(&edited, &self.adjustments);
        let size = super::preview::apply_operations(
            node,
            frame_width as u32,
            frame_height as u32,
            self.operations.as_deref(),
            &edited,
            1.,
            &Operations::new(Vec::new()),
            self.geometry,
        );
        for _ in 0..pushed {
            edited.pop();
        }
        let Ok((edited_width, edited_height)) = size else {
            frame.snapshot(snapshot, width, height);
            return;
        };
        let (edited_width, edited_height) = (edited_width as f64, edited_height as f64);

        // Markup on top, after the colours, as when saving
        if !self.markup.is_empty() {
            let (matrix, (markup_width, markup_height)) =
                markup::operations_matrix(self.operations.as_deref(), self.frame_size);
            let bounds =
                graphene::Rect::new(0., 0., edited_width as f32, edited_height as f32);
            let cr = edited.append_cairo(&bounds);
            cr.rectangle(0., 0., markup_width, markup_height);
            cr.clip();
            cr.transform(matrix);
            markup::draw(&cr, &self.markup);
        }

        let Some(node) = edited.to_node() else {
            return;
        };
        snapshot.save();
        snapshot.scale(
            (width / edited_width.max(1.)) as f32,
            (height / edited_height.max(1.)) as f32,
        );
        snapshot.append_node(&node);
        snapshot.restore();
    }
}
