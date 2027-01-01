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

//! Builds the widgets of the library

use super::*;

impl LpGallery {
    pub(super) fn build(&self) {
        let obj = self.obj();
        obj.add_css_class("gallery");

        // Sidebar
        self.sidebar.add_css_class("navigation-sidebar");
        // A click changes the entry; the highlight stays on the shown
        // entry, also when focus moves
        self.sidebar.connect_row_activated(glib::clone!(
            #[weak]
            obj,
            move |_, row| {
                let imp = obj.imp();
                let source = imp.sources.borrow().get(row.index() as usize).cloned();
                if source == Some(Source::More) {
                    let open = settings().boolean("sidebar-more-open");
                    let _ = settings().set_boolean("sidebar-more-open", !open);
                    let index = row.index();
                    imp.fill_sidebar();
                    // The rows are new: focus stays on More, so the keys
                    // go on into the group
                    if let Some(row) = imp.sidebar.row_at_index(index) {
                        row.grab_focus();
                    }
                    return;
                }
                if let Some(source) = source {
                    // Any row, the chosen one too, leaves an open photo
                    if imp.pages.visible_child_name().as_deref() == Some("viewer") {
                        let _ = obj.activate_action("win.show-gallery", None);
                    }
                    obj.show_grid();
                    imp.show_source(source);
                    // GTK selected the row before the source changed,
                    // and the selection handler put it back
                    imp.sidebar.select_row(Some(row));
                    // A sidebar over a narrow window gets out of the way
                    if imp.split.is_collapsed() {
                        imp.split.set_show_sidebar(false);
                    }
                }
            }
        ));
        self.sidebar.connect_row_selected(glib::clone!(
            #[weak]
            obj,
            move |sidebar, row| {
                let imp = obj.imp();
                // Moving with the keys moves the highlight too; it goes
                // back to the shown entry when focus leaves
                if sidebar.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN) {
                    return;
                }
                let current = imp.source.borrow().clone();
                let index = imp.sources.borrow().iter().position(|source| Some(source) == current.as_ref());
                if let Some(index) = index
                    && row.map(|row| row.index() as usize) != Some(index)
                    && let Some(row) = sidebar.row_at_index(index as i32)
                {
                    sidebar.select_row(Some(&row));
                }
            }
        ));
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(glib::clone!(
            #[weak]
            obj,
            move |_| {
                let imp = obj.imp();
                let current = imp.source.borrow().clone();
                let index = imp.sources.borrow().iter().position(|source| Some(source) == current.as_ref());
                if let Some(row) = index.and_then(|index| imp.sidebar.row_at_index(index as i32)) {
                    imp.sidebar.select_row(Some(&row));
                }
            }
        ));
        self.sidebar.add_controller(focus);
        // An album dropped on the sidebar is pinned there
        let drop = gtk::DropTarget::new(String::static_type(), gdk::DragAction::COPY);
        drop.connect_drop(glib::clone!(
            #[weak]
            obj,
            #[upgrade_or]
            false,
            move |_, value, _, y| {
                let Ok(text) = value.get::<String>() else {
                    return false;
                };
                let imp = obj.imp();
                // Photos dropped on an album go into it
                if text.starts_with(ITEMS_PREFIX) {
                    let source = imp
                        .sidebar
                        .row_at_y(y as i32)
                        .and_then(|row| imp.sources.borrow().get(row.index() as usize).cloned());
                    if let Some(Source::Album(album)) = source {
                        imp.move_selection(album);
                        return true;
                    }
                    return false;
                }
                imp.pin(&text, true);
                true
            }
        ));
        self.sidebar.add_controller(drop);

        // Cameras, phones and memory cards come and go
        let volumes = gio::VolumeMonitor::get();
        for signal in ["mount-added", "mount-removed", "mount-changed"] {
            volumes.connect_local(
                signal,
                false,
                glib::clone!(
                    #[weak]
                    obj,
                    #[upgrade_or]
                    None,
                    move |_| {
                        obj.imp().fill_sidebar();
                        None
                    }
                ),
            );
        }
        self.volumes.replace(Some(volumes));

        // The list only shows headings its header function sets: each
        // group's name, with space above it; More opens and closes
        self.sidebar.set_header_func(glib::clone!(
            #[weak]
            obj,
            move |row, _| {
                let imp = obj.imp();
                let index = row.index() as usize;
                let entry = imp.sidebar_headers.borrow().get(&index).cloned();
                let Some(title) = entry else {
                    row.set_header(None::<&gtk::Widget>);
                    return;
                };
                let Some(title) = title else {
                    // Only space, before the More row
                    let space = gtk::Box::new(gtk::Orientation::Vertical, 0);
                    space.set_size_request(-1, 10);
                    row.set_header(Some(&space));
                    return;
                };
                let label = gtk::Label::new(Some(&title));
                label.add_css_class("heading");
                label.add_css_class("dimmed");
                label.set_halign(gtk::Align::Start);
                label.set_hexpand(true);
                let header = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                header.add_css_class("sidebar-heading");
                header.set_margin_start(12);
                header.set_margin_end(12);
                header.set_margin_top(if index == 0 { 4 } else { 14 });
                header.set_margin_bottom(4);
                header.append(&label);
                if index == imp.more_index.get() {
                    let open = settings().boolean("sidebar-more-open");
                    let arrow = gtk::Image::from_icon_name(if open {
                        "glance-chevron-down-symbolic"
                    } else {
                        "glance-right-symbolic"
                    });
                    arrow.add_css_class("dimmed");
                    header.append(&arrow);
                    let click = gtk::GestureClick::new();
                    click.connect_released(glib::clone!(
                        #[weak]
                        obj,
                        move |_, _, _, _| {
                            let open = settings().boolean("sidebar-more-open");
                            let _ = settings().set_boolean("sidebar-more-open", !open);
                            obj.imp().fill_sidebar();
                        }
                    ));
                    header.add_controller(click);
                    header.set_cursor_from_name(Some("pointer"));
                    header.set_tooltip_text(Some(&if open { gettext("Fold") } else { gettext("Show More") }));
                }
                row.set_header(Some(&header));
            }
        ));

        let sidebar_scroll = gtk::ScrolledWindow::new();
        sidebar_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        sidebar_scroll.set_child(Some(&self.sidebar));
        let sidebar_header = adw::HeaderBar::new();
        sidebar_header.pack_start(&self.search_button);
        sidebar_header.pack_end(&self.menu_button);
        sidebar_header.pack_end(&self.viewer_menu_button);
        self.viewer_menu_button.set_icon_name("glance-more-symbolic");
        self.viewer_menu_button.set_tooltip_text(Some(&gettext("Main Menu")));
        self.viewer_menu_button.set_visible(false);
        self.viewer_menu_button.connect_clicked(glib::clone!(
            #[weak]
            obj,
            move |button| {
                let imp = obj.imp();
                let borrowed = imp.borrowed_menu.borrow().clone();
                if let Some((viewer, popover)) = borrowed
                    && let Some(bounds) = button.compute_bounds(&viewer)
                {
                    popover.set_pointing_to(Some(&gdk::Rectangle::new(
                        bounds.x() as i32,
                        bounds.y() as i32,
                        bounds.width() as i32,
                        bounds.height() as i32,
                    )));
                    popover.popup();
                }
            }
        ));
        sidebar_header.set_title_widget(Some(&adw::WindowTitle::new("Blick", "")));
        let sidebar_view = adw::ToolbarView::new();
        sidebar_view.add_top_bar(&sidebar_header);
        sidebar_view.set_content(Some(&sidebar_scroll));

        // Years, months or all photos
        for (name, label) in [
            ("years", gettext("Years")),
            ("months", gettext("Months")),
            ("all", gettext("All Photos")),
        ] {
            let toggle = adw::Toggle::new();
            toggle.set_name(Some(name));
            toggle.set_label(Some(&label));
            self.switcher.add(toggle);
        }
        self.switcher.set_active_name(Some("all"));
        self.switcher.connect_active_name_notify(glib::clone!(
            #[weak]
            obj,
            move |switcher| {
                let view = match switcher.active_name().as_deref() {
                    Some("years") => View::Years,
                    Some("months") => View::Months,
                    _ => View::All,
                };
                let imp = obj.imp();
                imp.view.set(Some(view));
                if !imp.restoring_view.get() {
                    let key = format!("{:?}", imp.source.borrow().clone().unwrap_or(Source::Library));
                    imp.views.borrow_mut().insert(key, view);
                }
                imp.show_view();
            }
        ));
        self.view.set(Some(View::All));

        let zoom_out = gtk::Button::from_icon_name("minus-large-symbolic");
        zoom_out.set_tooltip_text(Some(&gettext("Smaller Thumbnails")));
        zoom_out.connect_clicked(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().change_zoom(-1)
        ));
        let zoom_in = gtk::Button::from_icon_name("plus-large-symbolic");
        zoom_in.set_tooltip_text(Some(&gettext("Larger Thumbnails")));
        zoom_in.connect_clicked(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().change_zoom(1)
        ));
        let zoom = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        zoom.add_css_class("linked");
        zoom.append(&zoom_out);
        zoom.append(&zoom_in);

        let menu = gio::Menu::new();
        let section = gio::Menu::new();
        section.append(Some(&gettext("_Open…")), Some("win.open"));
        section.append(Some(&gettext("_New Window")), Some("app.new-window"));
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some(&gettext("_Slideshow")), Some("gallery.slideshow"));
        menu.append_section(None, &section);
        let section = gio::Menu::new();
        section.append(Some(&gettext("_Preferences")), Some("app.preferences"));
        section.append(Some(&gettext("_Keyboard Shortcuts")), Some("app.shortcuts"));
        section.append(Some(&gettext("_About Blick")), Some("win.about"));
        menu.append_section(None, &section);
        let menu_button = &self.menu_button;
        menu_button.set_icon_name("glance-more-symbolic");
        menu_button.set_menu_model(Some(&menu));
        self.grid_menu.replace(Some(menu));
        menu_button.set_primary(true);
        self.pages.connect_visible_child_name_notify(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().sync_menu()
        ));
        menu_button.set_tooltip_text(Some(&gettext("Main Menu")));

        let sidebar_toggle = gtk::ToggleButton::new();
        sidebar_toggle.set_icon_name("glance-sidebar-symbolic");
        sidebar_toggle.set_tooltip_text(Some(&gettext("Show Sidebar")));

        let sort_section = gio::Menu::new();
        sort_section.append(Some(&gettext("_Newest First")), Some("gallery.sort::newest"));
        sort_section.append(Some(&gettext("_Oldest First")), Some("gallery.sort::oldest"));
        sort_section.append(Some(&gettext("_Name (A–Z)")), Some("gallery.sort::name"));
        sort_section.append(Some(&gettext("_Size (Largest First)")), Some("gallery.sort::size"));
        sort_section.append(Some(&gettext("_Type")), Some("gallery.sort::type"));
        let view_section = gio::Menu::new();
        view_section.append(Some(&gettext("Show _Whole Photos")), Some("gallery.library-whole-photos"));
        sort_section.append_section(None, &view_section);
        let sort_button = gtk::MenuButton::new();
        sort_button.set_icon_name("glance-sort-symbolic");
        sort_button.set_tooltip_text(Some(&gettext("Sort")));
        sort_button.set_create_popup_func(glib::clone!(
            #[weak]
            obj,
            #[strong]
            sort_section,
            move |button| {
                // Albums sort their own way
                let albums = obj.imp().source.borrow().as_ref() == Some(&Source::Albums);
                if albums {
                    let menu = gio::Menu::new();
                    menu.append(Some(&gettext("_Name")), Some("gallery.album-sort::name"));
                    menu.append(Some(&gettext("_Newest Photo")), Some("gallery.album-sort::newest"));
                    menu.append(Some(&gettext("_Most Items")), Some("gallery.album-sort::count"));
                    button.set_menu_model(Some(&menu));
                } else if matches!(*obj.imp().source.borrow(), Some(Source::Comics | Source::Books)) {
                    let menu = gio::Menu::new();
                    menu.append(Some(&gettext("_Recently Read")), Some("gallery.comics-sort::recent"));
                    menu.append(Some(&gettext("Recently _Added")), Some("gallery.comics-sort::added"));
                    menu.append(Some(&gettext("_Title (A–Z)")), Some("gallery.comics-sort::title"));
                    button.set_menu_model(Some(&menu));
                } else {
                    button.set_menu_model(Some(&sort_section));
                }
            }
        ));
        self.sort_button.replace(Some(sort_button.clone()));
        self.install_actions();
        // F5 starts a slideshow, as in GNOME's image viewer; over an open
        // photo it loads the photo again
        let slideshow = gtk::EventControllerKey::new();
        slideshow.connect_key_pressed(glib::clone!(
            #[weak]
            obj,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                if key == gdk::Key::F5 && obj.imp().pages.visible_child_name().as_deref() == Some("grid") {
                    obj.imp().start_slideshow();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        obj.add_controller(slideshow);
        // Escape ends selecting
        let escape = gtk::EventControllerKey::new();
        escape.connect_key_pressed(glib::clone!(
            #[weak]
            obj,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, _| {
                let imp = obj.imp();
                if key == gdk::Key::Escape && imp.select_button.is_active() {
                    imp.leave_selection();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        obj.add_controller(escape);

        let search_button = &self.search_button;
        search_button.set_icon_name("glance-search-symbolic");
        search_button.set_tooltip_text(Some(&gettext("Search")));
        // Searching shows the grid, also from an open photo
        search_button.connect_toggled(glib::clone!(
            #[weak]
            obj,
            move |button| {
                if button.is_active() {
                    obj.show_grid();
                }
            }
        ));
        search_button
            .bind_property("active", &self.search_bar, "search-mode-enabled")
            .sync_create()
            .bidirectional()
            .build();
        // Beside the entry, to keep the search as a smart album
        self.save_search_button.set_child(Some(&gtk::Label::with_mnemonic(&gettext("_Save as Album"))));
        self.save_search_button.set_action_name(Some("gallery.save-search"));
        self.save_search_button.add_css_class("flat");
        self.save_search_button.set_visible(false);
        let search_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        search_box.append(&self.search);
        search_box.append(&self.save_search_button);
        self.search_bar.set_child(Some(&search_box));
        self.search_bar.connect_entry(&self.search);
        self.search.set_hexpand(true);
        self.search.set_max_width_chars(40);
        self.search.set_placeholder_text(Some(&gettext("Search names, dates, places and text")));
        self.search.connect_search_changed(glib::clone!(
            #[weak]
            obj,
            move |entry| {
                crate::perf::after_draw(&obj, &format!("search {:?}", entry.text()), std::time::Instant::now());
                let imp = obj.imp();
                imp.ask_servers();
                imp.refresh();
            }
        ));

        // A check in a circle, as on phones
        self.select_button.set_icon_name("glance-check-circle-symbolic");
        self.select_button.set_tooltip_text(Some(&gettext("Select")));
        self.select_button.connect_toggled(glib::clone!(
            #[weak]
            obj,
            move |button| {
                button.set_tooltip_text(Some(&if button.is_active() {
                    gettext("Cancel")
                } else {
                    gettext("Select")
                }));
                if button.is_active() {
                    obj.imp().enter_selection();
                } else {
                    obj.imp().leave_selection();
                }
            }
        ));

        self.new_album_button.set_icon_name("glance-add-symbolic");
        self.new_album_button.set_tooltip_text(Some(&gettext("New Album")));
        self.new_album_button.set_action_name(Some("gallery.new-album"));
        self.new_album_button.set_visible(false);
        self.import_button.set_child(Some(&{
            let content = adw::ButtonContent::new();
            content.set_icon_name("glance-import-symbolic");
            content.set_label(&gettext("_Import"));
            content.set_use_underline(true);
            content
        }));
        self.import_button.set_action_name(Some("gallery.import"));
        self.select_copies_button.set_label(&gettext("Select Extra Copies"));
        self.select_copies_button
            .set_tooltip_text(Some(&gettext("Keeps the best copy of each and selects the rest")));
        self.select_copies_button.set_visible(false);
        self.select_copies_button.connect_clicked(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().select_extra_copies()
        ));
        self.import_button.add_css_class("suggested-action");
        self.import_button.set_visible(false);

        self.zoom_box.append(&zoom);
        self.selection_title.add_css_class("heading");
        self.page_title.add_css_class("heading");
        self.title_stack.add_named(&self.switcher, Some("switcher"));
        self.title_stack.add_named(&self.page_title, Some("title"));
        self.title_stack.add_named(&self.selection_title, Some("selection"));
        self.title_stack.set_hhomogeneous(false);

        self.select_all_button.set_label(&gettext("Select All"));
        self.select_all_button.set_action_name(Some("gallery.select-all"));
        self.select_all_button.set_visible(false);

        self.back_button.set_icon_name("glance-back-symbolic");
        self.back_button.set_tooltip_text(Some(&gettext("Back")));
        self.back_button.set_visible(false);
        self.back_button.connect_clicked(glib::clone!(
            #[weak]
            obj,
            move |_| {
                let back = obj.imp().back_to.take();
                if let Some(back) = back {
                    obj.imp().show_source(back);
                }
            }
        ));

        // The mouse's back button and Alt+Left go back, as in a browser
        let back_click = gtk::GestureClick::new();
        back_click.set_button(8);
        back_click.set_propagation_phase(gtk::PropagationPhase::Capture);
        back_click.connect_pressed(glib::clone!(
            #[weak]
            obj,
            move |gesture, _, _, _| {
                if obj.imp().go_back() {
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
            }
        ));
        obj.add_controller(back_click);
        let back_keys = gtk::ShortcutController::new();
        back_keys.add_shortcut(gtk::Shortcut::new(
            gtk::ShortcutTrigger::parse_string("<Alt>Left"),
            Some(gtk::CallbackAction::new(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, _| {
                    if obj.imp().go_back() {
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
            ))),
        ));
        obj.add_controller(back_keys);

        // A two-finger swipe to the right on the touchpad goes back from
        // an album, show or other page opened from another one. Photos
        // have their own swipes, to the next and previous one.
        let swipe = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::BOTH_AXES,
        );
        swipe.set_propagation_phase(gtk::PropagationPhase::Capture);
        let swiped = std::rc::Rc::new(std::cell::Cell::new(0f64));
        swipe.connect_scroll_begin({
            let swiped = swiped.clone();
            move |_| swiped.set(0.)
        });
        swipe.connect_scroll(glib::clone!(
            #[weak]
            obj,
            #[strong]
            swiped,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |controller, dx, dy| {
                let imp = obj.imp();
                let on_page = imp.back_button.is_visible()
                    && imp.pages.visible_child_name().as_deref() == Some("grid");
                if !on_page
                    || controller.unit() != gdk::ScrollUnit::Surface
                    || dx.abs() <= dy.abs()
                {
                    return glib::Propagation::Proceed;
                }
                let total = swiped.get() + finger_sign(controller) * dx;
                swiped.set(total);
                if total > 120. {
                    swiped.set(f64::NEG_INFINITY);
                    imp.go_back();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        ));
        obj.add_controller(swipe);

        let header = adw::HeaderBar::new();
        header.pack_start(&self.back_button);
        header.pack_start(&sidebar_toggle);
        header.pack_start(&self.zoom_box);
        header.pack_start(&self.select_all_button);
        header.set_title_widget(Some(&self.title_stack));
        header.pack_end(&self.select_button);
        header.pack_end(&sort_button);

        header.pack_end(&self.new_album_button);
        header.pack_end(&self.import_button);
        header.pack_end(&self.select_copies_button);
        self.add_photos_button.set_icon_name("glance-add-symbolic");
        self.add_photos_button.set_tooltip_text(Some(&gettext("Add Photos")));
        self.add_photos_button.set_action_name(Some("gallery.add-to-album"));
        self.add_photos_button.set_visible(false);
        header.pack_end(&self.add_photos_button);

        // Years and months as cards
        setup_card_flow(&self.years);
        self.years.set_margin_top(18);
        self.months_box.set_orientation(gtk::Orientation::Vertical);
        self.months_box.set_valign(gtk::Align::Start);
        self.months_box.set_margin_bottom(18);
        let years_scroll = gtk::ScrolledWindow::new();
        years_scroll.set_child(Some(&self.years));
        let months_scroll = gtk::ScrolledWindow::new();
        months_scroll.set_child(Some(&self.months_box));
        for scroll in [&years_scroll, &months_scroll] {
            self.wake_with(scroll);
        }

        // All photos: month titles and rows of tiles, every row's height
        // known so scrolling is steady
        let timeline = LpTimeline::default();
        timeline.add_css_class("gallery-list");
        let all_scroll = gtk::ScrolledWindow::new();
        all_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        // The scrubber takes the scroll bar's place
        all_scroll.set_vscrollbar_policy(gtk::PolicyType::External);
        all_scroll.set_child(Some(&timeline));
        all_scroll.set_hexpand(true);
        self.list.replace(Some(timeline.clone()));
        timeline.connect_width_changed(glib::clone!(
            #[weak]
            obj,
            move || {
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().relayout()
                ));
            }
        ));
        all_scroll.vadjustment().connect_value_changed(glib::clone!(
            #[weak]
            obj,
            move |_| {
                obj.imp().update_scrubber_view();
                obj.imp().wake_scroll_waiters();
            }
        ));
        all_scroll.vadjustment().connect_page_size_notify(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().update_scrubber_view()
        ));
        self.scrubber.connect_jump(glib::clone!(
            #[weak]
            all_scroll,
            move |place| all_scroll.vadjustment().set_value(place)
        ));
        // The scrubber in its own column beside the grid, as in Verso,
        // so it never covers the photos. The grid runs under the whole header and keeps a margin
        // for the scrubber, so the header's edge spans the window
        // minus most of the grid's own edge margin, so the years sit close
        timeline.set_margin_end(scrubber::WIDTH - 8);
        let all = gtk::Overlay::new();
        all.set_child(Some(&all_scroll));
        self.scrubber.add_css_class("gallery-scrubber");
        self.scrubber.set_halign(gtk::Align::End);
        all.add_overlay(&self.scrubber);

        let empty = adw::StatusPage::new();
        empty.set_icon_name(Some("glance-library-symbolic"));
        empty.set_title(&gettext("No Photos"));
        empty.set_description(Some(&gettext(
            "Photos and videos in your library folders show here",
        )));
        let loading = adw::Spinner::new();
        loading.set_size_request(32, 32);
        loading.set_halign(gtk::Align::Center);
        loading.set_valign(gtk::Align::Center);

        // Albums: one card per folder, dragged to the sidebar to pin it
        self.albums.set_selection_mode(gtk::SelectionMode::None);
        self.albums.set_homogeneous(true);
        self.albums.set_valign(gtk::Align::Start);
        self.albums.set_column_spacing(12);
        self.albums.set_row_spacing(12);
        self.albums.set_margin_top(18);
        self.albums.set_margin_bottom(18);
        self.albums.set_margin_start(18);
        self.albums.set_margin_end(18);
        self.albums.set_max_children_per_line(12);
        let albums_scroll = gtk::ScrolledWindow::new();
        albums_scroll.set_child(Some(&self.albums));
        self.wake_with(&albums_scroll);
        self.stack.add_named(&albums_scroll, Some("albums"));

        // Places: one card per area photos were taken in
        self.places.set_selection_mode(gtk::SelectionMode::None);
        self.places.set_homogeneous(true);
        self.places.set_valign(gtk::Align::Start);
        self.places.set_column_spacing(12);
        self.places.set_row_spacing(12);
        self.places.set_margin_top(18);
        self.places.set_margin_bottom(18);
        self.places.set_margin_start(18);
        self.places.set_margin_end(18);
        self.places.set_max_children_per_line(12);
        let places_scroll = gtk::ScrolledWindow::new();
        places_scroll.set_child(Some(&self.places));
        self.wake_with(&places_scroll);
        self.stack.add_named(&places_scroll, Some("places"));

        // People: a face and a name for each
        self.people_grid.set_selection_mode(gtk::SelectionMode::None);
        self.people_grid.set_homogeneous(true);
        self.people_grid.set_valign(gtk::Align::Start);
        self.people_grid.set_column_spacing(12);
        self.people_grid.set_row_spacing(18);
        self.people_grid.set_margin_top(18);
        self.people_grid.set_margin_bottom(18);
        self.people_grid.set_margin_start(18);
        self.people_grid.set_margin_end(18);
        self.people_grid.set_max_children_per_line(12);
        let people_scroll = gtk::ScrolledWindow::new();
        people_scroll.set_child(Some(&self.people_grid));
        self.stack.add_named(&people_scroll, Some("people"));
        self.no_people.set_icon_name(Some("glance-people-symbolic"));
        self.no_people.set_title(&gettext("No People Yet"));
        self.no_people.set_description(Some(&gettext(
            "Name people in Immich or PhotoPrism, and they show here with their photos",
        )));
        self.stack.add_named(&self.no_people, Some("no-people"));

        // Films and shows: posters of one shape, the name under each
        // Even, tight gaps: the cells are as wide as the posters
        self.posters.set_selection_mode(gtk::SelectionMode::None);
        self.posters.set_homogeneous(false);
        self.posters.set_valign(gtk::Align::Start);
        self.posters.set_halign(gtk::Align::Start);
        self.posters.set_column_spacing(14);
        self.posters.set_row_spacing(18);
        self.posters.set_margin_top(18);
        self.posters.set_margin_bottom(18);
        self.posters.set_margin_start(18);
        self.posters.set_margin_end(18);
        self.posters.set_max_children_per_line(12);
        let posters_scroll = gtk::ScrolledWindow::new();
        posters_scroll.set_child(Some(&self.posters));
        self.stack.add_named(&posters_scroll, Some("posters"));

        // A show: its seasons in a drop-down, the season's episodes below
        self.seasons.set_halign(gtk::Align::End);
        self.seasons.set_valign(gtk::Align::Center);
        self.seasons.connect_selected_notify(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().fill_episodes()
        ));
        self.episodes.add_css_class("boxed-list");
        self.episodes.set_selection_mode(gtk::SelectionMode::None);
        self.episodes.connect_row_activated(glib::clone!(
            #[weak]
            obj,
            move |_, row| {
                let imp = obj.imp();
                let list = imp.episode_paths.borrow().clone();
                if let Some(path) = list.get(row.index() as usize) {
                    imp.open_video(path, &list);
                }
            }
        ));
        let show_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
        show_box.set_margin_top(18);
        show_box.set_margin_bottom(18);
        show_box.set_margin_start(18);
        show_box.set_margin_end(18);
        self.show_header.set_spacing(18);
        self.show_header.set_margin_bottom(12);
        show_box.append(&self.show_header);
        self.season_label.add_css_class("title-4");
        self.season_label.set_halign(gtk::Align::Start);
        self.season_label.set_hexpand(true);
        let season_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        season_row.append(&self.season_label);
        season_row.append(&self.seasons);
        show_box.append(&season_row);
        show_box.append(&self.episodes);
        let show_clamp = adw::Clamp::new();
        show_clamp.set_maximum_size(900);
        show_clamp.set_child(Some(&show_box));
        let show_scroll = gtk::ScrolledWindow::new();
        show_scroll.set_child(Some(&show_clamp));
        self.wake_with(&show_scroll);
        self.stack.add_named(&show_scroll, Some("show"));

        // Comics: the books last read, one after another, then all of them
        self.comics_hero.set_spacing(24);
        self.comics_hero.set_allow_scroll_wheel(false);
        let dots = adw::CarouselIndicatorDots::new();
        dots.set_carousel(Some(&self.comics_hero));
        let section = &self.comics_hero_box;
        section.set_orientation(gtk::Orientation::Vertical);
        section.set_spacing(6);
        section.set_margin_bottom(12);
        // In line with the covers, which the grid moves in a little
        section.set_margin_start(3);
        self.comics_title.set_margin_start(3);
        section.append(&self.comics_hero);
        section.append(&dots);
        // Turns to the next book now and then
        glib::timeout_add_seconds_local(8, glib::clone!(
            #[weak(rename_to = carousel)]
            self.comics_hero,
            #[upgrade_or]
            glib::ControlFlow::Break,
            move || {
                let count = carousel.n_pages();
                // Not under the pointer, nor with the focus on its button
                let used = carousel.state_flags().contains(gtk::StateFlags::PRELIGHT) || carousel.focus_child().is_some();
                if count > 1 && carousel.is_mapped() && !used {
                    let next = (carousel.position().round() as u32 + 1) % count;
                    carousel.scroll_to(&carousel.nth_page(next), true);
                }
                glib::ControlFlow::Continue
            }
        ));
        // Only under the books last read, to tell the two apart
        let library_title = &self.comics_title;
        library_title.add_css_class("title-4");
        library_title.set_halign(gtk::Align::Start);
        let library = &self.comics_library;
        library.set_selection_mode(gtk::SelectionMode::None);
        library.set_homogeneous(false);
        library.set_valign(gtk::Align::Start);
        library.set_halign(gtk::Align::Start);
        library.set_column_spacing(14);
        library.set_row_spacing(18);
        library.set_max_children_per_line(12);
        library.set_min_children_per_line(2);
        let comics_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
        comics_box.set_margin_top(18);
        comics_box.set_margin_bottom(18);
        comics_box.set_margin_start(18);
        comics_box.set_margin_end(18);
        comics_box.append(section);
        comics_box.append(library_title);
        comics_box.append(library);
        let comics_scroll = gtk::ScrolledWindow::new();
        comics_scroll.set_child(Some(&comics_box));
        self.wake_with(&comics_scroll);
        self.stack.add_named(&comics_scroll, Some("comics"));

        // A comic series: its cover and buttons, then each book
        self.comic_books.set_selection_mode(gtk::SelectionMode::None);
        self.comic_books.add_css_class("boxed-list");
        self.comic_books.set_valign(gtk::Align::Start);
        let series_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
        series_box.set_margin_top(18);
        series_box.set_margin_bottom(18);
        series_box.set_margin_start(18);
        series_box.set_margin_end(18);
        self.comic_header.set_spacing(18);
        self.comic_header.set_margin_bottom(12);
        series_box.append(&self.comic_header);
        self.comic_books_title.add_css_class("title-4");
        self.comic_books_title.set_halign(gtk::Align::Start);
        series_box.append(&self.comic_books_title);
        series_box.append(&self.comic_books);
        let series_clamp = adw::Clamp::new();
        series_clamp.set_maximum_size(900);
        series_clamp.set_child(Some(&series_box));
        let series_scroll = gtk::ScrolledWindow::new();
        series_scroll.set_child(Some(&series_clamp));
        self.wake_with(&series_scroll);
        self.stack.add_named(&series_scroll, Some("comic-series"));

        // Long press, then drag over tiles to select them
        let drag_select = gtk::EventControllerLegacy::new();
        drag_select.set_propagation_phase(gtk::PropagationPhase::Capture);
        drag_select.connect_event(glib::clone!(
            #[weak]
            obj,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |controller, event| {
                let imp = obj.imp();
                match event.event_type() {
                    gdk::EventType::MotionNotify | gdk::EventType::TouchUpdate
                        if imp.drag_selecting.get() =>
                    {
                        if let Some(list) = controller.widget() {
                            imp.drag_select_at(&list, event);
                        }
                        return glib::Propagation::Stop;
                    }
                    gdk::EventType::ButtonRelease
                    | gdk::EventType::TouchEnd
                    | gdk::EventType::TouchCancel => imp.drag_selecting.set(false),
                    _ => {}
                }
                glib::Propagation::Proceed
            }
        ));
        timeline.add_controller(drag_select);

        let no_location = &self.no_location;
        no_location.set_title(&gettext("No Photos With a Location"));
        no_location.set_description(Some(&gettext(
            "Photos taken with location turned on show here",
        )));
        self.stack.add_named(no_location, Some("no-location"));

        // An empty album, with a way to fill it
        let empty_album = adw::StatusPage::new();
        empty_album.set_icon_name(Some("glance-albums-symbolic"));
        empty_album.set_title(&gettext("Album Is Empty"));
        empty_album.set_description(Some(&gettext(
            "Add photos and videos from your computer, or select them in the library and choose Add to Album",
        )));
        let add_photos = gtk::Button::with_mnemonic(&gettext("_Add Photos…"));
        add_photos.add_css_class("pill");
        add_photos.add_css_class("suggested-action");
        add_photos.set_halign(gtk::Align::Center);
        add_photos.set_action_name(Some("gallery.add-to-album"));
        empty_album.set_child(Some(&add_photos));
        self.stack.add_named(&empty_album, Some("empty-album"));

        // Any other page with nothing in it says so
        self.stack.add_named(&self.nothing, Some("nothing"));
        self.stack.add_named(&loading, Some("loading"));
        self.stack.add_named(&empty, Some("empty"));
        self.stack.add_named(&years_scroll, Some("years"));
        self.stack.add_named(&months_scroll, Some("months"));
        self.stack.add_named(&all, Some("all"));
        // Pages switch at once, which feels quickest
        self.stack.set_transition_type(gtk::StackTransitionType::None);
        self.stack.connect_visible_child_notify(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().wake_scroll_waiters()
        ));

        let selection_box = gtk::CenterBox::new();
        selection_box.add_css_class("toolbar");
        let labelled = |icon: &str, label: &str| {
            let content = adw::ButtonContent::new();
            content.set_icon_name(icon);
            content.set_label(label);
            content.set_use_underline(true);
            // In a narrow window the labels are cut, not the bar
            content.set_can_shrink(true);
            content
        };
        let move_to = gtk::MenuButton::new();
        move_to.set_child(Some(&labelled("glance-albums-symbolic", &gettext("_Add to Album"))));
        move_to.set_direction(gtk::ArrowType::Up);
        move_to.add_css_class("flat");
        move_to.set_can_shrink(true);
        move_to.set_create_popup_func(glib::clone!(
            #[weak]
            obj,
            move |button| button.set_menu_model(Some(&obj.imp().move_menu()))
        ));
        // Sends the selection to a cloud account
        let upload = &self.upload_button;
        upload.set_child(Some(&labelled("glance-cloud-symbolic", &gettext("_Upload"))));
        upload.set_direction(gtk::ArrowType::Up);
        upload.add_css_class("flat");
        upload.set_can_shrink(true);
        upload.set_create_popup_func(|button| {
            let menu = gio::Menu::new();
            for account in crate::cloud::upload_accounts() {
                let item = gio::MenuItem::new(
                    Some(&account.label()),
                    Some(&gio::Action::print_detailed_name("gallery.upload", Some(&account.id.to_variant()))),
                );
                menu.append_item(&item);
            }
            button.set_menu_model(Some(&menu));
        });
        let start = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        start.append(&move_to);
        start.append(upload);
        let trash = gtk::Button::new();
        trash.set_child(Some(&labelled("glance-trash-symbolic", &gettext("_Delete"))));
        trash.set_action_name(Some("gallery.trash"));
        trash.add_css_class("flat");
        trash.set_can_shrink(true);
        trash.add_css_class("error");
        let favorite = gtk::Button::new();
        favorite.set_child(Some(&labelled("glance-heart-symbolic", &gettext("_Favorite"))));
        favorite.set_action_name(Some("gallery.favorite"));
        favorite.add_css_class("flat");
        favorite.set_can_shrink(true);
        selection_box.set_start_widget(Some(&start));
        let paste = &self.paste_button;
        paste.set_child(Some(&labelled("glance-adjust-symbolic", &gettext("_Paste Adjustments"))));
        paste.set_action_name(Some("gallery.paste-adjustments"));
        paste.add_css_class("flat");
        paste.set_can_shrink(true);
        let center = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        center.append(&favorite);
        center.append(paste);
        selection_box.set_center_widget(Some(&center));
        selection_box.set_end_widget(Some(&trash));

        // In Recently Deleted: put back, or delete for good
        let trash_box = gtk::CenterBox::new();
        trash_box.add_css_class("toolbar");
        let restore = gtk::Button::new();
        restore.set_child(Some(&labelled("glance-unarchive-symbolic", &gettext("_Restore"))));
        restore.set_action_name(Some("gallery.restore"));
        restore.add_css_class("flat");
        let forever = gtk::Button::new();
        forever.set_child(Some(&labelled("glance-trash-symbolic", &gettext("Delete _Permanently"))));
        forever.set_action_name(Some("gallery.delete-forever"));
        forever.add_css_class("flat");
        forever.add_css_class("error");
        trash_box.set_start_widget(Some(&restore));
        trash_box.set_end_widget(Some(&forever));

        self.bar_stack.add_named(&selection_box, Some("normal"));
        self.bar_stack.add_named(&trash_box, Some("trash"));
        self.selection_bar.set_child(Some(&self.bar_stack));
        self.selection_bar.set_transition_type(gtk::RevealerTransitionType::SlideUp);

        let content = adw::ToolbarView::new();
        content.add_top_bar(&header);
        content.add_top_bar(&self.search_bar);
        content.set_content(Some(&self.stack));
        content.add_bottom_bar(&self.selection_bar);
        // Typing searches in the grid, not over an open photo
        self.search_bar.set_key_capture_widget(Some(&content));

        // Larger or smaller thumbnails: a pinch on the touchpad, Ctrl and
        // the mouse wheel, or Ctrl and plus or minus
        let pinch = gtk::GestureZoom::new();
        pinch.connect_begin(glib::clone!(
            #[weak]
            obj,
            move |_, _| {
                let imp = obj.imp();
                imp.pinch_base.set(1.);
                imp.pinching.set(true);
                imp.pinch_generation.set(imp.pinch_generation.get() + 1);
                // A scroll still gliding stops
                if let Some(scrolled) = imp
                    .list
                    .borrow()
                    .as_ref()
                    .and_then(|list| list.parent())
                    .and_downcast::<gtk::ScrolledWindow>()
                {
                    scrolled.set_kinetic_scrolling(false);
                    scrolled.set_kinetic_scrolling(true);
                }
            }
        ));
        pinch.connect_scale_changed(glib::clone!(
            #[weak]
            obj,
            move |gesture, scale| {
                let imp = obj.imp();
                let base = imp.pinch_base.get();
                // Over a photo, the pinch is the photo's own
                if imp.pinch_open.get().is_none()
                    && imp.pages.visible_child_name().as_deref() == Some("viewer")
                {
                    return;
                }
                // A photo opened: it follows the fingers, growing out of
                // its thumbnail
                if imp.pinch_open.get().is_some() {
                    return;
                }
                // Pinching out past the largest thumbnails opens the
                // photo under the fingers, like Apple Photos
                if scale > base * 1.1 && imp.zoom.get() + 1 >= TILE_SIZES.len() {
                    let tile = gesture.bounding_box_center().and_then(|(x, y)| {
                        let widget = gesture.widget()?;
                        let picked = widget.pick(x, y, gtk::PickFlags::DEFAULT)?;
                        std::iter::successors(Some(picked), |w| w.parent())
                            .find(|w| w.has_css_class("gallery-tile"))
                    });
                    if let Some(tile) = tile
                        && !imp.select_button.is_active()
                    {
                        let path = PathBuf::from(tile.widget_name().as_str());
                        imp.pinch_open.set(Some(scale));
                        imp.open_growing(&tile, &path);
                    }
                    return;
                }
                // The thumbnail between the fingers stays between them
                let anchor = gesture.bounding_box_center().and_then(|(x, y)| {
                    let list = imp.list.borrow().clone()?;
                    let point = imp.pages.compute_point(&list, &graphene::Point::new(x as f32, y as f32))?;
                    Some((f64::from(point.x()), f64::from(point.y())))
                });
                if scale > base * 1.25 {
                    imp.pinch_base.set(scale);
                    imp.zoom_anchor.set(anchor);
                    imp.change_zoom(1);
                } else if scale < base * 0.8 {
                    imp.pinch_base.set(scale);
                    imp.zoom_anchor.set(anchor);
                    imp.change_zoom(-1);
                }
            }
        ));
        // Let go: the photo opens fully, or goes back into the grid
        let pinch_done = glib::clone!(
            #[weak]
            obj,
            move || {
                let imp = obj.imp();
                imp.pinch_open.set(None);
                // Lifting the fingers may still scroll a little
                let generation = imp.pinch_generation.get();
                glib::timeout_add_local_once(
                    std::time::Duration::from_millis(200),
                    glib::clone!(
                        #[weak]
                        obj,
                        move || {
                            let imp = obj.imp();
                            if imp.pinch_generation.get() == generation {
                                imp.pinching.set(false);
                            }
                        }
                    ),
                );
            }
        );
        let done = pinch_done.clone();
        pinch.connect_end(move |_, _| done());
        pinch.connect_cancel(move |_, _| pinch_done());
        // On the pages, so it goes on once the photo is in front
        self.pages.add_controller(pinch);

        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        wheel.connect_scroll(glib::clone!(
            #[weak]
            obj,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |controller, _, dy| {
                // A pinch does not scroll as well
                if obj.imp().pinching.get() {
                    return glib::Propagation::Stop;
                }
                if !controller.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                    return glib::Propagation::Proceed;
                }
                // Touchpads scroll in small steps: zoom once a step adds up
                let imp = obj.imp();
                let anchor = imp.grid_pointer.get().and_then(|(x, y)| {
                    let list = imp.list.borrow().clone()?;
                    let point = controller.widget()?.compute_point(&list, &graphene::Point::new(x as f32, y as f32))?;
                    Some((f64::from(point.x()), f64::from(point.y())))
                });
                imp.zoom_anchor.set(anchor);
                let total = imp.wheel_total.get() + dy;
                if total.abs() >= 1. {
                    imp.wheel_total.set(0.);
                    imp.change_zoom(if total < 0. { 1 } else { -1 });
                } else {
                    imp.wheel_total.set(total);
                }
                glib::Propagation::Stop
            }
        ));
        content.add_controller(wheel);
        let pointer = gtk::EventControllerMotion::new();
        pointer.connect_motion(glib::clone!(
            #[weak]
            obj,
            move |_, x, y| obj.imp().grid_pointer.set(Some((x, y)))
        ));
        pointer.connect_leave(glib::clone!(
            #[weak]
            obj,
            move |_| obj.imp().grid_pointer.set(None)
        ));
        content.add_controller(pointer);

        let keys = gtk::ShortcutController::new();
        keys.set_scope(gtk::ShortcutScope::Global);
        for (key, step) in [
            (gdk::Key::plus, 1),
            (gdk::Key::equal, 1),
            (gdk::Key::KP_Add, 1),
            (gdk::Key::minus, -1),
            (gdk::Key::KP_Subtract, -1),
        ] {
            keys.add_shortcut(gtk::Shortcut::new(
                Some(gtk::KeyvalTrigger::new(key, gdk::ModifierType::CONTROL_MASK)),
                Some(gtk::CallbackAction::new(glib::clone!(
                    #[weak]
                    obj,
                    #[weak]
                    content,
                    #[upgrade_or]
                    glib::Propagation::Proceed,
                    move |_, _| {
                        // Only while the grid shows; an open photo zooms itself
                        if !content.is_mapped() {
                            return glib::Propagation::Proceed;
                        }
                        obj.imp().change_zoom(step);
                        glib::Propagation::Stop
                    }
                ))),
            ));
        }
        content.add_controller(keys);

        let split = &self.split;
        split.set_sidebar(Some(&sidebar_view));
        self.pages.add_named(&content, Some("grid"));
        self.pages.add_named(&self.viewer, Some("viewer"));
        self.pages.add_named(&self.reader, Some("reader"));
        self.build_slideshow();
        self.pages.add_named(&self.slideshow.view, Some("slideshow"));
        self.pages.add_named(&self.book_reader, Some("book"));
        self.pages.add_named(&self.audiobook_player, Some("audiobook"));
        let closed = glib::clone!(
            #[weak]
            obj,
            move || {
                let imp = obj.imp();
                imp.pages.set_visible_child_name("grid");
                if let Some(shown) = imp.sidebar_before_media.take() {
                    imp.split.set_show_sidebar(shown);
                }
                imp.refresh();
                // Keys such as Alt and Left work on from here, and the
                // page stays where it was scrolled to
                if imp.back_button.is_visible() {
                    imp.back_button.grab_focus();
                } else if let Some(row) = imp.sidebar.selected_row() {
                    row.grab_focus();
                }
            }
        );
        self.reader.connect_closed(closed.clone());
        self.book_reader.connect_closed(closed.clone());
        self.audiobook_player.connect_closed(closed);
        self.connect_swipe_down();
        self.pages.set_transition_type(gtk::StackTransitionType::Crossfade);
        self.pages.set_transition_duration(150);
        split.set_content(Some(&self.pages));
        split.set_min_sidebar_width(180.);
        split.set_max_sidebar_width(240.);
        split
            .bind_property("show-sidebar", &sidebar_toggle, "active")
            .sync_create()
            .bidirectional()
            .build();
        // In narrow windows, and whenever the sidebar was hidden, as from
        // the photo viewer: there is always a way to bring it back
        let toggle_shown = glib::clone!(
            #[weak]
            sidebar_toggle,
            move |split: &adw::OverlaySplitView| {
                sidebar_toggle.set_visible(split.is_collapsed() || !split.shows_sidebar());
            }
        );
        toggle_shown(split);
        split.connect_collapsed_notify(toggle_shown.clone());
        split.connect_show_sidebar_notify(toggle_shown);

        // Narrow windows show the sidebar on demand, early enough that
        // the grid keeps three columns
        let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            720.,
            adw::LengthUnit::Sp,
        ));
        breakpoint.add_setter(split, "collapsed", Some(&true.to_value()));
        let breakpoint_bin = adw::BreakpointBin::new();
        breakpoint_bin.set_size_request(360, 294);
        breakpoint_bin.add_breakpoint(breakpoint);
        // Narrower still, the zoom buttons make room for the names of the
        // views; pinching and Ctrl with the wheel zoom there too
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
            adw::BreakpointConditionLengthType::MaxWidth,
            520.,
            adw::LengthUnit::Sp,
        ));
        narrow.add_setter(split, "collapsed", Some(&true.to_value()));
        narrow.add_setter(&zoom, "visible", Some(&false.to_value()));
        breakpoint_bin.add_breakpoint(narrow);
        breakpoint_bin.set_child(Some(split));
        obj.set_child(Some(&breakpoint_bin));

        // The rows follow the width, when it changes
        // (after the layout pass, not in the middle of it)
        all_scroll.hadjustment().connect_page_size_notify(glib::clone!(
            #[weak]
            obj,
            move |_| {
                glib::idle_add_local_once(glib::clone!(
                    #[weak]
                    obj,
                    move || obj.imp().relayout()
                ));
            }
        ));
        obj.connect_map(|obj| {
            glib::idle_add_local_once(glib::clone!(
                #[weak]
                obj,
                move || obj.imp().relayout()
            ));
        });
    }
}
