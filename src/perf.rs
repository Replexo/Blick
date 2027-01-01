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

//! How long things take, in the debug log, to keep Blick fast. Nothing is
//! measured unless the log asks for it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::LazyLock;
use std::time::Instant;

use gtk::prelude::*;
use gtk::{gdk, glib};

/// When Blick started
pub static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Whether timings are logged
pub fn enabled() -> bool {
    tracing::enabled!(target: "blick::perf", tracing::Level::DEBUG)
}

/// Logs how long `what` took, from `since` until `widget` is next drawn,
/// that is until the change shows
pub fn after_draw(widget: &impl IsA<gtk::Widget>, what: &str, since: Instant) {
    if !enabled() {
        return;
    }
    let what = what.to_string();
    let Some(clock) = widget.frame_clock() else {
        tracing::debug!(target: "blick::perf", "perf: {what} {:.1} ms (not shown)", ms(since));
        return;
    };
    let handler: Rc<RefCell<Option<glib::SignalHandlerId>>> = Rc::default();
    let id = clock.connect_after_paint(glib::clone!(
        #[strong]
        handler,
        move |clock| {
            tracing::debug!(target: "blick::perf", "perf: {what} {:.1} ms", ms(since));
            if let Some(id) = handler.take() {
                clock.disconnect(id);
            }
        }
    ));
    handler.replace(Some(id));
    clock.request_phase(gdk::FrameClockPhase::PAINT);
}

/// Logs frames that took long to lay out and draw, as they make scrolling
/// and animations stutter
pub fn watch_frames(window: &impl IsA<gtk::Widget>) {
    if !enabled() {
        return;
    }
    window.connect_realize(|window| {
        let Some(clock) = window.frame_clock() else {
            return;
        };
        let began = Rc::new(std::cell::Cell::new(None::<Instant>));
        clock.connect_update(glib::clone!(
            #[strong]
            began,
            move |_| began.set(Some(Instant::now()))
        ));
        let first = std::cell::Cell::new(true);
        clock.connect_after_paint(move |_| {
            if first.replace(false) {
                tracing::debug!(target: "blick::perf", "perf: first frame {:.1} ms", ms(*START));
            }
            if let Some(began) = began.take() {
                tracing::trace!(target: "blick::perf", "perf: frame {:.2} ms", ms(began));
            }
        });
    });
}

/// Logs how long after the start `what` happened
pub fn mark(what: &str) {
    tracing::debug!(target: "blick::perf", "perf: mark {what} {:.1} ms", ms(*START));
}

/// Milliseconds since `since`
pub fn ms(since: Instant) -> f64 {
    since.elapsed().as_secs_f64() * 1000.
}
