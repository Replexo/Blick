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

//! The map and places

use super::*;

impl LpGallery {
    /// The map, made the first time it is shown
    pub(super) fn ensure_map(&self) -> (shumate::SimpleMap, shumate::MarkerLayer) {
        if let Some(map) = self.map.borrow().clone() {
            return map;
        }
        let obj = self.obj();
        let map = shumate::SimpleMap::new();
        let registry = shumate::MapSourceRegistry::with_defaults();
        if let Some(source) = registry.by_id(shumate::MAP_SOURCE_OSM_MAPNIK) {
            map.set_map_source(Some(&source));
        }
        map.set_show_zoom_buttons(true);
        map.add_css_class("gallery-map");
        // The tiles darken with the app, so the photos on the map stand
        // out instead of the map
        if let Some(inner) = map.map() {
            let mut child = inner.first_child();
            while let Some(widget) = child {
                if widget.is::<shumate::MapLayer>() {
                    widget.add_css_class("map-tiles");
                }
                child = widget.next_sibling();
            }
        }
        let style = adw::StyleManager::default();
        if style.is_dark() {
            map.add_css_class("dark-map");
        }
        style.connect_dark_notify(glib::clone!(
            #[weak]
            map,
            move |style| {
                if style.is_dark() {
                    map.add_css_class("dark-map");
                } else {
                    map.remove_css_class("dark-map");
                }
            }
        ));
        // One unit, the one people there use
        if let Some(scale) = map.scale() {
            let imperial = ["LC_ALL", "LC_MEASUREMENT", "LANG"]
                .iter()
                .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()))
                .is_some_and(|locale| ["_US", "_LR", "_MM"].iter().any(|x| locale.contains(x)));
            scale.set_unit(if imperial {
                shumate::Unit::Imperial
            } else {
                shumate::Unit::Metric
            });
        }
        let viewport = map.viewport().expect("map has a viewport");
        let layer = shumate::MarkerLayer::new(&viewport);
        map.add_overlay_layer(&layer);
        viewport.set_zoom_level(3.);
        // Never zoomed out past one world: below the zoom where the
        // world covers the map, it shows several times over
        map.add_tick_callback(|map, _| {
            if let Some(viewport) = map.viewport() {
                let tile = map
                    .map_source()
                    .map_or(256., |source| source.tile_size() as f64)
                    .max(1.);
                let side = map.width().max(map.height()).max(1) as f64;
                let min = (side / tile).log2().ceil().max(0.) as u32;
                if viewport.min_zoom_level() != min {
                    viewport.set_min_zoom_level(min);
                    if viewport.zoom_level() < min as f64 {
                        viewport.set_zoom_level(min as f64);
                    }
                }
            }
            glib::ControlFlow::Continue
        });
        // Nearby photos join up as the map zooms out
        viewport.connect_zoom_level_notify(glib::clone!(
            #[weak]
            obj,
            move |viewport| {
                let imp = obj.imp();
                let zoom = viewport.zoom_level().floor() as i32;
                if imp.map_zoom.replace(zoom) != zoom {
                    imp.fill_markers();
                }
            }
        ));
        self.stack.add_named(&map, Some("map"));
        self.map.replace(Some((map.clone(), layer.clone())));
        (map, layer)
    }

    pub(super) fn fill_map(&self) {
        let (map, _) = self.ensure_map();
        let items = self.shown();
        self.fill_markers();
        // Starts over where most photos were taken
        if let Some((lat, lon, _)) = clusters(&items, 5.).into_iter().max_by_key(|(_, _, list)| list.len())
            && let Some(viewport) = map.viewport()
        {
            if let Some(map) = map.map() {
                map.center_on(lat, lon);
            }
            if viewport.zoom_level() < 4. {
                viewport.set_zoom_level(5.);
            }
        }
    }

    /// One marker per group of photos, each group a square of about
    /// 50 pixels at the current zoom
    pub(super) fn fill_markers(&self) {
        let Some((map, layer)) = self.map.borrow().clone() else {
            return;
        };
        let obj = self.obj();
        layer.remove_all();
        let zoom = map.viewport().map_or(3., |viewport| viewport.zoom_level());
        let cell = 360. / 2_f64.powf(zoom.floor()) * 0.2;
        let items = self.shown();
        for (lat, lon, list) in clusters(&items, cell) {
            let picture = self.picture(&list[0].path, 48);
            picture.add_css_class("map-photo");
            let marker_box = gtk::Overlay::new();
            marker_box.set_child(Some(&picture));
            if list.len() > 1 {
                let count = gtk::Label::new(Some(&list.len().to_string()));
                count.add_css_class("map-count");
                count.set_halign(gtk::Align::End);
                count.set_valign(gtk::Align::Start);
                marker_box.add_overlay(&count);
            }
            let (row, column) = cell_of((lat, lon), cell);
            on_click(&marker_box, glib::clone!(
                #[weak]
                obj,
                move || obj.imp().show_source_from(Source::Area { row, column, cell }, Source::Map)
            ));
            let marker = shumate::Marker::new();
            marker.set_child(Some(&marker_box));
            marker.set_location(lat, lon);
            layer.add_marker(&marker);
        }
    }

    /// Cards for the towns photos were taken in, the most photos first;
    /// the towns are looked up once, away from the main thread
    pub(in crate::widgets::gallery) fn fill_places(&self) {
        self.places.remove_all();
        let obj = self.obj();
        let items = self.shown();
        if self.look_up_places() {
            return;
        }
        let mut places: HashMap<String, Vec<&Item>> = HashMap::new();
        for item in items.iter() {
            if let Some(name) = self.place_names.borrow().get(&item.path) {
                places.entry(name.clone()).or_default().push(item);
            }
        }
        let mut places: Vec<(String, Vec<&Item>)> = places.into_iter().collect();
        places.sort_by_key(|(_, list)| std::cmp::Reverse(list.len()));
        for (name, list) in places {
            // The town as the title; its country and count under it
            let (town, country) = match name.split_once(", ") {
                Some((town, country)) => (town.to_owned(), Some(country.to_owned())),
                None => (name.clone(), None),
            };
            let count = count_text(list.iter().copied());
            let caption = match country {
                // Translators: A country and a count, such as "France · 3 photos"
                Some(country) => gettext_f("{} · {}", [country, count]),
                None => count,
            };
            let card = self.card(Some(list[0]), &town, &caption, 184);
            on_click(&card, glib::clone!(
                #[weak]
                obj,
                move || obj.imp().show_source_from(Source::Place(name.clone()), Source::Places)
            ));
            self.places.append(&card);
        }
    }
}
