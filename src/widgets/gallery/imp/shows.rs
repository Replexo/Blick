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

//! A TV show and its episodes

use super::cards::{detail_line, detail_text};
use super::*;

impl LpGallery {
    /// A show's seasons in the drop-down, keeping the season chosen
    pub(in crate::widgets::gallery) fn fill_show(&self) {
        let mut seasons: Vec<u32> = self
            .shown()
            .iter()
            .filter_map(|item| library::episode(&item.path).map(|episode| episode.season))
            .collect();
        seasons.sort_unstable();
        seasons.dedup();
        let chosen = self.season_list.borrow().get(self.seasons.selected() as usize).copied();
        let labels: Vec<String> = seasons
            .iter()
            .map(|season| gettext_f("Season {}", [season.to_string()]))
            .collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        self.season_list.replace(seasons.clone());
        self.seasons.set_model(Some(&gtk::StringList::new(&labels)));
        self.seasons.set_visible(seasons.len() > 1);
        let index = chosen.and_then(|season| seasons.iter().position(|x| *x == season)).unwrap_or(0);
        self.seasons.set_selected(index as u32);
        self.fill_show_header();
        self.fill_episodes();
    }

    /// The show's poster and name, how many episodes there are, and a
    /// button to go on where it was left
    pub(super) fn fill_show_header(&self) {
        while let Some(child) = self.show_header.first_child() {
            self.show_header.remove(&child);
        }
        let Some(Source::Show(name)) = self.source.borrow().clone() else {
            return;
        };
        let mut episodes: Vec<(library::Episode, Item)> = self
            .shown()
            .iter()
            .filter_map(|item| Some((library::episode(&item.path)?, item.clone())))
            .collect();
        episodes.sort_by(|a, b| a.0.cmp(&b.0));
        let Some((_, first)) = episodes.first().cloned() else {
            return;
        };
        let files: Vec<gio::File> = episodes.iter().map(|(_, item)| gio::File::for_path(&item.path)).collect();
        let states = crate::widgets::video_player::watch_states(&files);
        // The first episode not played to the end, where it was left
        let next = states.iter().position(|(_, watched)| !watched).unwrap_or(0);
        let (next_episode, next_item) = episodes[next].clone();
        let resume_at = states[next].0;

        let sizer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        sizer.set_size_request(POSTER_WIDTH, POSTER_WIDTH * 3 / 2);
        sizer.add_css_class("gallery-sizer");
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Cover);
        let frame = gtk::Overlay::new();
        frame.set_child(Some(&sizer));
        frame.add_overlay(&picture);
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.add_css_class("poster");
        frame.set_valign(gtk::Align::Start);
        let weak = picture.downgrade();
        let title = name.clone();
        glib::spawn_future_local(async move {
            if let Some(texture) = poster(first.path.clone(), title, first.duration, true).await
                && let Some(picture) = weak.upgrade()
            {
                picture.set_paintable(Some(&texture));
                fade_in(&picture, 200);
            }
        });

        let seasons = self.season_list.borrow().len() as u32;
        let count = ngettext("{} episode", "{} episodes", episodes.len() as u32)
            .replace("{}", &episodes.len().to_string());
        let detail = if seasons > 1 {
            // Translators: Seasons and episodes, such as "3 seasons · 24 episodes"
            gettext_f(
                "{} · {}",
                [ngettext("{} season", "{} seasons", seasons).replace("{}", &seasons.to_string()), count],
            )
        } else {
            count
        };
        let detail = detail_line(&detail);

        let episode_name = gettext_f(
            "S{} E{}",
            [next_episode.season.to_string(), next_episode.number.to_string()],
        );
        let play_label = match resume_at {
            Some(seconds) => gettext_f(
                "Resume {} · {}",
                [episode_name, crate::widgets::video_player::format_time(gst::ClockTime::from_seconds(seconds as u64))],
            ),
            None => gettext_f("Play {}", [episode_name]),
        };
        let play = gtk::Button::with_label(&play_label);
        play.add_css_class("pill");
        play.add_css_class("suggested-action");
        let list: Vec<PathBuf> = episodes.iter().map(|(_, item)| item.path.clone()).collect();
        let path = next_item.path.clone();
        play.connect_clicked(glib::clone!(
            #[weak(rename_to = gallery)]
            self.obj(),
            #[strong]
            list,
            move |_| gallery.imp().open_video(&path, &list)
        ));
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_margin_top(6);
        buttons.append(&play);
        if resume_at.is_some() {
            let restart = gtk::Button::with_label(&gettext("From the Start"));
            restart.add_css_class("pill");
            let path = next_item.path.clone();
            restart.connect_clicked(glib::clone!(
                #[weak(rename_to = gallery)]
                self.obj(),
                move |_| {
                    crate::widgets::video_player::forget_saved_position(&gio::File::for_path(&path));
                    gallery.imp().open_video(&path, &list);
                }
            ));
            buttons.append(&restart);
        }

        let text = detail_text(&name, &[detail.upcast_ref(), buttons.upcast_ref()]);
        self.show_header.append(&frame);
        self.show_header.append(&text);
    }

    /// The chosen season's episodes, in order, each with a picture,
    /// its number and name and how long it is
    pub(super) fn fill_episodes(&self) {
        self.episodes.remove_all();
        let Some(season) = self.season_list.borrow().get(self.seasons.selected() as usize).copied() else {
            return;
        };
        let mut episodes: Vec<(library::Episode, Item)> = self
            .shown()
            .iter()
            .filter_map(|item| Some((library::episode(&item.path)?, item.clone())))
            .filter(|(episode, _)| episode.season == season)
            .collect();
        episodes.sort_by(|a, b| a.0.cmp(&b.0));
        // The drop-down names the season when there are several
        self.season_label.set_label(&if self.seasons.is_visible() {
            ngettext("{} Episode", "{} Episodes", episodes.len() as u32).replace("{}", &episodes.len().to_string())
        } else {
            gettext_f("Season {}", [season.to_string()])
        });
        self.episode_paths
            .replace(episodes.iter().map(|(_, item)| item.path.clone()).collect());
        let files: Vec<gio::File> = episodes.iter().map(|(_, item)| gio::File::for_path(&item.path)).collect();
        let states = crate::widgets::video_player::watch_states(&files);
        // Episode names from the internet, looked up once per show
        let show = episodes.first().map(|(episode, _)| episode.show.clone()).unwrap_or_default();
        let names = self.episode_names.borrow().get(&show).cloned();
        if names.is_none() && !show.is_empty() {
            let obj = self.obj();
            glib::spawn_future_local(glib::clone!(
                #[weak]
                obj,
                async move {
                    let found = crate::media_info::show(&show).await.map(|info| info.episodes);
                    let imp = obj.imp();
                    imp.episode_names.borrow_mut().insert(show.clone(), found.unwrap_or_default());
                    if imp.source.borrow().as_ref() == Some(&Source::Show(show)) {
                        imp.fill_episodes();
                    }
                }
            ));
        }
        for ((episode, item), (left_at, watched)) in episodes.into_iter().zip(states) {
            let picture = self.picture(&item.path, 0);
            // How far it was watched, along the picture's bottom
            let fraction = match (left_at, item.duration) {
                _ if watched => Some(1.),
                (Some(at), Some(total)) if total > 0 => Some((at / f64::from(total)).clamp(0., 1.)),
                _ => None,
            };
            if let Some(fraction) = fraction {
                let progress = gtk::ProgressBar::new();
                progress.set_fraction(fraction);
                progress.add_css_class("episode-progress");
                progress.set_valign(gtk::Align::End);
                picture.add_overlay(&progress);
            }
            if let Some(sizer) = picture.child() {
                sizer.set_size_request(160, 90);
            }
            picture.set_valign(gtk::Align::Center);
            picture.add_css_class("episode-picture");
            let known = names
                .as_ref()
                .and_then(|names| names.get(&(episode.season, episode.number)))
                .cloned()
                .unwrap_or_default();
            let name = if known.is_empty() { episode.title.clone() } else { known };
            let title = if name.is_empty() {
                gettext_f("Episode {}", [episode.number.to_string()])
            } else {
                format!("{}. {}", episode.number, name)
            };
            let title = gtk::Label::new(Some(&title));
            title.add_css_class("heading");
            title.set_halign(gtk::Align::Start);
            title.set_wrap(true);
            title.set_xalign(0.);
            let text = gtk::Box::new(gtk::Orientation::Vertical, 4);
            text.set_valign(gtk::Align::Center);
            text.append(&title);
            if let Some(seconds) = item.duration {
                let minutes = gettext_f("{} min", [(seconds.div_ceil(60)).to_string()]);
                let line = match left_at {
                    _ if watched => gettext_f("Watched · {}", [minutes]),
                    Some(at) => gettext_f(
                        "{} min left",
                        [((f64::from(seconds) - at).max(0.) / 60.).ceil().max(1.).to_string()],
                    ),
                    None => minutes,
                };
                let length = gtk::Label::new(Some(&line));
                length.add_css_class("dimmed");
                length.set_halign(gtk::Align::Start);
                text.append(&length);
            }
            let content = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            content.set_margin_top(6);
            content.set_margin_bottom(6);
            content.set_margin_start(6);
            content.set_margin_end(6);
            content.append(&picture);
            text.set_hexpand(true);
            content.append(&text);
            if watched {
                let check = gtk::Image::from_icon_name("glance-check-circle-symbolic");
                check.add_css_class("dimmed");
                check.set_margin_end(6);
                check.set_tooltip_text(Some(&gettext("Watched")));
                content.append(&check);
            }
            let row = gtk::ListBoxRow::new();
            row.set_child(Some(&content));
            row.set_activatable(true);
            self.episodes.append(&row);
        }
        self.wake_scroll_waiters();
    }
}
