// Copyright (c) 2026 Blick contributors
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads e-books, a chapter at a time, in the reader's own font and size

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use adw::prelude::*;
use adw::subclass::prelude::*;

use crate::book::{self, Block, Book};
use crate::comic::{self, Progress};
use crate::deps::*;
use crate::util::gettext::*;

const SIZES: std::ops::RangeInclusive<i32> = 10..=32;

fn settings() -> gio::Settings {
    gio::Settings::new(crate::config::APP_ID)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct LpBookReader {
        pub(super) title: adw::WindowTitle,
        pub(super) contents: gtk::ListBox,
        pub(super) contents_button: gtk::MenuButton,
        pub(super) scroller: gtk::ScrolledWindow,
        pub(super) page: gtk::Box,
        pub(super) text: gtk::TextView,
        /// The right page, in two-page view: the same text, further on
        pub(super) right_text: gtk::TextView,
        pub(super) right_scroller: gtk::ScrolledWindow,
        pub(super) right_page: gtk::Box,
        pub(super) next_button: gtk::Button,
        pub(super) stack: gtk::Stack,
        pub(super) problem: adw::StatusPage,
        pub(super) css: gtk::CssProvider,
        pub(super) size_label: gtk::Label,

        pub(super) path: RefCell<PathBuf>,
        pub(super) book: RefCell<Option<Book>>,
        /// The chapters in the menu, by row
        pub(super) listed: RefCell<Vec<usize>>,
        pub(super) chapter: Cell<usize>,
        /// Counts the books opened, so one that loads long does not replace
        /// a later one
        pub(super) generation: Cell<u32>,
        /// Where to be once the text has its height
        pub(super) pending: Cell<Option<f64>>,
        pub(super) save_later: RefCell<Option<glib::SourceId>>,
        pub(super) closed: RefCell<Option<Box<dyn Fn()>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpBookReader {
        const NAME: &'static str = "LpBookReader";
        type Type = super::LpBookReader;
        type ParentType = adw::Bin;
    }

    impl ObjectImpl for LpBookReader {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().build();
        }

        fn dispose(&self) {
            if let Some(source) = self.save_later.take() {
                source.remove();
            }
        }
    }

    impl WidgetImpl for LpBookReader {}
    impl BinImpl for LpBookReader {}
}

glib::wrapper! {
    pub struct LpBookReader(ObjectSubclass<imp::LpBookReader>)
        @extends gtk::Widget, adw::Bin,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Default for LpBookReader {
    fn default() -> Self {
        glib::Object::new()
    }
}

/// The narrowest reader that shows two pages side by side
const TWO_PAGES_WIDTH: i32 = 760;

impl LpBookReader {
    fn build(&self) {
        let imp = self.imp();
        let header = adw::HeaderBar::new();
        let back = gtk::Button::from_icon_name("glance-back-symbolic");
        back.set_tooltip_text(Some(&gettext("Back")));
        back.connect_clicked(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.close()
        ));
        header.pack_start(&back);
        header.set_title_widget(Some(&imp.title));

        // The chapters
        imp.contents.add_css_class("navigation-sidebar");
        imp.contents.connect_row_activated(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_, row| {
                let imp = obj.imp();
                imp.contents_button.popdown();
                let chapter = imp.listed.borrow().get(row.index() as usize).copied();
                if let Some(chapter) = chapter {
                    obj.show_chapter(chapter, 0.);
                }
            }
        ));
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroll.set_propagate_natural_height(true);
        scroll.set_max_content_height(480);
        scroll.set_size_request(280, -1);
        scroll.set_child(Some(&imp.contents));
        let popover = gtk::Popover::new();
        popover.set_child(Some(&scroll));
        imp.contents_button.set_popover(Some(&popover));
        imp.contents_button.set_icon_name("glance-contents-symbolic");
        imp.contents_button.set_tooltip_text(Some(&gettext("Contents")));

        // Text size and font
        let smaller = gtk::Button::with_label("A−");
        smaller.set_tooltip_text(Some(&gettext("Smaller Text")));
        let larger = gtk::Button::with_label("A+");
        larger.set_tooltip_text(Some(&gettext("Larger Text")));
        for (button, step) in [(&smaller, -1), (&larger, 1)] {
            button.connect_clicked(glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move |_| obj.change_size(step)
            ));
        }
        imp.size_label.add_css_class("numeric");
        imp.size_label.set_width_chars(4);
        let sizes = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        sizes.set_halign(gtk::Align::Center);
        sizes.append(&smaller);
        sizes.append(&imp.size_label);
        sizes.append(&larger);
        let serif = gtk::CheckButton::with_mnemonic(&gettext("Book _Font"));
        settings().bind("book-serif", &serif, "active").build();
        let two = gtk::CheckButton::with_mnemonic(&gettext("_Two Pages"));
        settings().bind("book-two-pages", &two, "active").build();
        let options = gtk::Box::new(gtk::Orientation::Vertical, 12);
        options.append(&sizes);
        options.append(&serif);
        options.append(&two);
        let popover = gtk::Popover::new();
        popover.set_child(Some(&options));
        let text_button = gtk::MenuButton::new();
        text_button.set_icon_name("glance-text-symbolic");
        text_button.set_tooltip_text(Some(&gettext("Text")));
        text_button.set_popover(Some(&popover));
        header.pack_end(&text_button);
        header.pack_end(&imp.contents_button);

        // The text
        imp.text.set_editable(false);
        imp.text.set_cursor_visible(false);
        imp.text.set_wrap_mode(gtk::WrapMode::WordChar);
        imp.text.add_css_class("book-text");
        imp.text.set_can_focus(false);
        imp.next_button.add_css_class("pill");
        imp.next_button.set_halign(gtk::Align::Center);
        imp.next_button.connect_clicked(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.step(1)
        ));
        imp.page.set_orientation(gtk::Orientation::Vertical);
        imp.page.set_spacing(36);
        imp.page.set_margin_top(36);
        imp.page.set_margin_bottom(48);
        imp.page.set_margin_start(24);
        imp.page.set_margin_end(24);
        imp.page.append(&imp.text);
        imp.page.append(&imp.next_button);
        let clamp = adw::Clamp::new();
        clamp.set_maximum_size(720);
        clamp.set_tightening_threshold(720);
        clamp.set_child(Some(&imp.page));
        imp.scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        imp.scroller.set_child(Some(&clamp));
        imp.scroller.set_hexpand(true);

        // Two pages: the right one shows the same text from where the left
        // one ends, and follows it; it is not scrolled on its own
        imp.right_text.set_editable(false);
        imp.right_text.set_cursor_visible(false);
        imp.right_text.set_wrap_mode(gtk::WrapMode::WordChar);
        imp.right_text.add_css_class("book-text");
        imp.right_text.set_can_focus(false);
        imp.right_page.set_orientation(gtk::Orientation::Vertical);
        imp.right_page.set_margin_top(36);
        imp.right_page.set_margin_bottom(48);
        imp.right_page.set_margin_start(24);
        imp.right_page.set_margin_end(24);
        imp.right_page.append(&imp.right_text);
        let right_clamp = adw::Clamp::new();
        right_clamp.set_maximum_size(720);
        right_clamp.set_tightening_threshold(720);
        right_clamp.set_child(Some(&imp.right_page));
        imp.right_scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        imp.right_scroller.set_vscrollbar_policy(gtk::PolicyType::External);
        imp.right_scroller.set_child(Some(&right_clamp));
        imp.right_scroller.set_hexpand(true);
        imp.right_scroller.set_can_target(false);
        let spread = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spread.set_homogeneous(true);
        spread.append(&imp.scroller);
        spread.append(&imp.right_scroller);
        imp.right_scroller.connect_visible_notify(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| obj.follow()
        ));
        let adjustment = imp.scroller.vadjustment();
        // The text is measured bit by bit: the place is found again until
        // the reader scrolls
        adjustment.connect_changed(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |adjustment| {
                if let Some(part) = obj.imp().pending.get() {
                    adjustment.set_value(part * (adjustment.upper() - adjustment.page_size()));
                }
            }
        ));
        for signal in ["changed", "value-changed"] {
            adjustment.connect_local(
                signal,
                false,
                glib::clone!(
                    #[weak(rename_to = obj)]
                    self,
                    #[upgrade_or]
                    None,
                    move |_| {
                        obj.follow();
                        None
                    }
                ),
            );
        }
        adjustment.connect_value_changed(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            move |_| {
                obj.show_place();
                obj.save_soon();
            }
        ));
        let scrolled = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        scrolled.set_propagation_phase(gtk::PropagationPhase::Capture);
        scrolled.connect_scroll(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, _, _| {
                obj.imp().pending.set(None);
                glib::Propagation::Proceed
            }
        ));
        imp.scroller.add_controller(scrolled);

        let spinner = adw::Spinner::new();
        spinner.set_size_request(48, 48);
        spinner.set_halign(gtk::Align::Center);
        spinner.set_valign(gtk::Align::Center);
        imp.problem.set_icon_name(Some("glance-book-symbolic"));
        imp.problem.set_title(&gettext("Could not Open Book"));
        imp.stack.add_named(&spinner, Some("loading"));
        imp.stack.add_named(&spread, Some("text"));
        imp.stack.add_named(&imp.problem, Some("problem"));

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&imp.stack));
        self.set_child(Some(&view));
        self.set_focusable(true);

        gtk::style_context_add_provider_for_display(
            &self.display(),
            &imp.css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        self.apply_font();
        self.show_two_pages();
        settings().connect_changed(
            Some("book-two-pages"),
            glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move |_, _| obj.show_two_pages()
            ),
        );
        for key in ["book-text-size", "book-serif"] {
            settings().connect_changed(
                Some(key),
                glib::clone!(
                    #[weak(rename_to = obj)]
                    self,
                    move |_, _| obj.apply_font()
                ),
            );
        }

        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            #[upgrade_or]
            glib::Propagation::Proceed,
            move |_, key, _, modifiers| obj.key(key, modifiers)
        ));
        self.add_controller(keys);
    }

    /// Calls `f` when the reader is left
    pub fn connect_closed(&self, f: impl Fn() + 'static) {
        self.imp().closed.replace(Some(Box::new(f)));
    }

    pub fn close(&self) {
        self.save();
        let imp = self.imp();
        imp.generation.set(imp.generation.get().wrapping_add(1));
        imp.book.take();
        imp.text.buffer().set_text("");
        if let Some(closed) = imp.closed.borrow().as_ref() {
            closed();
        }
    }

    /// Opens the book at `path` where it was left
    pub fn open(&self, path: &Path) {
        let imp = self.imp();
        let generation = imp.generation.get().wrapping_add(1);
        imp.generation.set(generation);
        imp.path.replace(path.to_path_buf());
        imp.book.take();
        imp.title.set_title(&comic::title(path));
        imp.title.set_subtitle("");
        imp.stack.set_visible_child_name("loading");
        let path = path.to_path_buf();
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = obj)]
            self,
            async move {
                let source = path.clone();
                let result = gio::spawn_blocking(move || book::open(&source))
                    .await
                    .unwrap_or_else(|_| Err("Could not read the book".into()));
                let imp = obj.imp();
                if imp.generation.get() != generation {
                    return;
                }
                match result {
                    Ok(book) => {
                        if let Some(title) = &book.title {
                            imp.title.set_title(title);
                        }
                        let saved = comic::progress().get(&path).copied().unwrap_or_default();
                        // Read to the end: from the start again
                        let place = if saved.read { 0 } else { saved.page };
                        let (chapter, part) = book::position(&book.chapters, place);
                        imp.book.replace(Some(book));
                        obj.fill_contents();
                        obj.show_chapter(chapter, part);
                        imp.stack.set_visible_child_name("text");
                        obj.grab_focus();
                    }
                    Err(err) => {
                        imp.problem.set_description(Some(&glib::markup_escape_text(&err)));
                        imp.stack.set_visible_child_name("problem");
                    }
                }
            }
        ));
    }

    fn fill_contents(&self) {
        let imp = self.imp();
        imp.contents.remove_all();
        let mut listed = Vec::new();
        if let Some(book) = imp.book.borrow().as_ref() {
            for (index, chapter) in book.chapters.iter().enumerate() {
                let Some(title) = &chapter.title else { continue };
                let label = gtk::Label::new(Some(title));
                label.set_xalign(0.);
                label.set_ellipsize(gtk::pango::EllipsizeMode::End);
                imp.contents.append(&label);
                listed.push(index);
            }
        }
        imp.contents_button.set_visible(!listed.is_empty());
        imp.listed.replace(listed);
    }

    /// Shows chapter `index`, `part` of the way down from 0 to 1
    fn show_chapter(&self, index: usize, part: f64) {
        let imp = self.imp();
        let borrowed = imp.book.borrow();
        let Some(book) = borrowed.as_ref() else {
            return;
        };
        let Some(chapter) = book.chapters.get(index) else {
            return;
        };
        imp.pending.set(Some(part));
        imp.chapter.set(index);
        fill(&imp.text, chapter, &book.images);
        // The same text on the right page, with its own copies of the pictures
        fill(&imp.right_text, chapter, &book.images);
        let last = index + 1 == book.chapters.len();
        imp.next_button.set_label(&if last {
            gettext("Finish")
        } else {
            match &book.chapters[index + 1].title {
                Some(title) => gettext_f("Next: {}", [title]),
                None => gettext("Continue"),
            }
        });
        let row = imp.listed.borrow().iter().rposition(|chapter| *chapter <= index);
        imp.contents.select_row(row.and_then(|row| imp.contents.row_at_index(row as i32)).as_ref());
        drop(borrowed);
        let adjustment = imp.scroller.vadjustment();
        adjustment.set_value(part * (adjustment.upper() - adjustment.page_size()).max(0.));
        self.show_place();
        self.save_soon();
        self.grab_focus();
    }

    /// Moves `step` chapters on; after the last the book is finished
    fn step(&self, step: isize) {
        let imp = self.imp();
        let count = imp.book.borrow().as_ref().map_or(0, |book| book.chapters.len());
        match imp.chapter.get().checked_add_signed(step) {
            Some(next) if next < count => self.show_chapter(next, 0.),
            Some(_) if step > 0 => {
                let path = imp.path.borrow().clone();
                comic::save_progress(&path, Progress { page: 999, pages: 1000, read: true, ..Progress::default() });
                imp.book.take();
                self.close();
            }
            _ => {}
        }
    }

    /// Thousandths of the book read up to the top of the window; all of it
    /// once the last line shows
    fn place(&self) -> Option<usize> {
        let imp = self.imp();
        let book = imp.book.borrow();
        let book = book.as_ref()?;
        let part = imp.pending.get().unwrap_or_else(|| {
            let adjustment = imp.scroller.vadjustment();
            let room = adjustment.upper() - adjustment.page_size();
            if room > 1. { adjustment.value() / room } else { 0. }
        });
        Some(book::thousandths(&book.chapters, imp.chapter.get(), part))
    }

    fn show_place(&self) {
        let Some(place) = self.place() else {
            return;
        };
        let imp = self.imp();
        let percent = format!("{} %", place / 10);
        let book = imp.book.borrow();
        let title = book.as_ref().and_then(|book| {
            book.chapters.iter().take(imp.chapter.get() + 1).rev().find_map(|chapter| chapter.title.clone())
        });
        imp.title.set_subtitle(&match title {
            Some(title) => format!("{title} · {percent}"),
            None => percent,
        });
    }

    fn save_soon(&self) {
        let imp = self.imp();
        if imp.save_later.borrow().is_some() {
            return;
        }
        let source = glib::timeout_add_seconds_local_once(
            2,
            glib::clone!(
                #[weak(rename_to = obj)]
                self,
                move || {
                    obj.imp().save_later.take();
                    obj.save();
                }
            ),
        );
        imp.save_later.replace(Some(source));
    }

    fn save(&self) {
        let Some(place) = self.place() else {
            return;
        };
        let path = self.imp().path.borrow().clone();
        let read = comic::progress().get(&path).is_some_and(|saved| saved.read);
        // Its end counts as read
        comic::save_progress(&path, Progress { page: place.max(1), pages: 1000, read, ..Progress::default() });
    }

    /// Whether the right page shows: when set, and where two pages fit
    fn two_pages(&self) -> bool {
        settings().boolean("book-two-pages") && self.width() >= TWO_PAGES_WIDTH
    }

    fn show_two_pages(&self) {
        let imp = self.imp();
        let shown = self.two_pages();
        if imp.right_scroller.is_visible() != shown {
            imp.right_scroller.set_visible(shown);
        }
        self.follow();
    }

    /// Where the right page starts: at the line cut by the left page's
    /// bottom, so no line is lost between them
    fn right_start(&self) -> f64 {
        let imp = self.imp();
        let adjustment = imp.scroller.vadjustment();
        let top = f64::from(imp.page.margin_top());
        let bottom = adjustment.value() + adjustment.page_size() - top;
        let start = self.line_top(bottom) + top;
        // A line taller than the page, such as a picture: the page after
        if start <= adjustment.value() + 1. { adjustment.value() + adjustment.page_size() } else { start }
    }

    /// Top of the shown line at `y` in the text, not of its paragraph
    fn line_top(&self, y: f64) -> f64 {
        let text = &self.imp().text;
        let Some(mut iter) = text.iter_at_location(0, y.max(0.) as i32) else {
            return y;
        };
        text.backward_display_line_start(&mut iter);
        f64::from(text.iter_location(&iter).y())
    }

    /// Moves the right page along with the left one
    fn follow(&self) {
        let imp = self.imp();
        // The window may have become too narrow, or wide enough
        if imp.right_scroller.is_visible() != self.two_pages() {
            imp.right_scroller.set_visible(self.two_pages());
        }
        if !imp.right_scroller.is_visible() {
            return;
        }
        let start = self.right_start();
        // Room below the text, so the right page can show the chapter's end
        let room = imp.scroller.vadjustment().page_size() as i32;
        if imp.right_page.margin_bottom() != room.max(48) {
            imp.right_page.set_margin_bottom(room.max(48));
        }
        let right = imp.right_scroller.vadjustment();
        right.set_value(start.min(right.upper() - right.page_size()).max(0.));
        // Past the end of the chapter, the right page is empty
        let end = imp.scroller.vadjustment().upper();
        imp.right_text.set_opacity(if start + 1. >= end { 0. } else { 1. });
    }

    fn change_size(&self, step: i32) {
        let settings = settings();
        let size = (settings.int("book-text-size") + step).clamp(*SIZES.start(), *SIZES.end());
        let _ = settings.set_int("book-text-size", size);
    }

    fn apply_font(&self) {
        let imp = self.imp();
        let settings = settings();
        let size = settings.int("book-text-size").clamp(*SIZES.start(), *SIZES.end());
        let font = if settings.boolean("book-serif") { "font-family: serif;" } else { "" };
        // The place stays, as every line moves
        if let Some(place) = self.place()
            && let Some(book) = imp.book.borrow().as_ref()
        {
            imp.pending.set(Some(book::position(&book.chapters, place).1));
        }
        imp.css.load_from_string(&format!(".book-text {{ font-size: {size}pt; {font} }}"));
        imp.size_label.set_label(&size.to_string());
    }

    fn key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> glib::Propagation {
        let imp = self.imp();
        if modifiers.contains(gdk::ModifierType::CONTROL_MASK) {
            match key {
                gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => self.change_size(1),
                gdk::Key::minus | gdk::Key::KP_Subtract => self.change_size(-1),
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        }
        let adjustment = imp.scroller.vadjustment();
        let end = adjustment.upper() - adjustment.page_size();
        let scroll = |by: f64| {
            imp.pending.set(None);
            adjustment.set_value((adjustment.value() + by).clamp(0., end.max(0.)));
        };
        // A line stays in sight; with two pages, both are turned
        let page = if self.two_pages() {
            let start = self.right_start();
            let top = f64::from(imp.page.margin_top());
            let next = self.line_top(start + adjustment.page_size() - top) + top;
            (next - adjustment.value()).max(adjustment.page_size())
        } else {
            adjustment.page_size() * 0.9
        };
        match key {
            gdk::Key::Escape => self.close(),
            gdk::Key::Down => scroll(80.),
            gdk::Key::Up => scroll(-80.),
            gdk::Key::Home => scroll(f64::MIN / 2.),
            gdk::Key::End => scroll(f64::MAX / 2.),
            gdk::Key::Right | gdk::Key::Page_Down | gdk::Key::space => {
                if adjustment.value() >= end - 1. {
                    self.step(1);
                } else {
                    scroll(page);
                }
            }
            gdk::Key::Left | gdk::Key::Page_Up | gdk::Key::BackSpace => {
                if adjustment.value() <= 1. && imp.chapter.get() > 0 {
                    self.show_chapter(imp.chapter.get() - 1, 1.);
                } else {
                    scroll(-page);
                }
            }
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }
}

/// Writes `chapter` into `view`
fn fill(view: &gtk::TextView, chapter: &book::Chapter, images: &std::collections::HashMap<String, Vec<u8>>) {
    let buffer = gtk::TextBuffer::new(None);
    let tag = |name: &str, properties: &[(&str, &dyn glib::value::ToValue)]| {
        let _ = buffer.create_tag(Some(name), properties);
    };
    tag("bold", &[("weight", &700)]);
    tag("italic", &[("style", &gtk::pango::Style::Italic)]);
    tag("small", &[("scale", &0.8)]);
    tag("center", &[("justification", &gtk::Justification::Center)]);
    tag("paragraph", &[("pixels-inside-wrap", &6), ("pixels-below-lines", &14)]);
    for (level, scale) in [(1, 1.7), (2, 1.45), (3, 1.25), (4, 1.1)] {
        tag(
            &format!("h{level}"),
            &[("weight", &700), ("scale", &scale), ("pixels-above-lines", &18), ("pixels-below-lines", &18)],
        );
    }
    for depth in 1..=6 {
        tag(&format!("in{depth}"), &[("left-margin", &(depth * 28))]);
    }
    let mut end = buffer.end_iter();
    for (index, block) in chapter.blocks.iter().enumerate() {
        if index > 0 {
            buffer.insert(&mut end, "\n");
        }
        match block {
            Block::Heading(level, text) => {
                buffer.insert_with_tags_by_name(&mut end, text, &[&format!("h{}", (*level).min(4))]);
            }
            Block::Paragraph { spans, indent, centered } => {
                let depth = format!("in{}", (*indent).min(6));
                for span in spans {
                    let mut tags = vec!["paragraph"];
                    for (on, name) in [
                        (span.bold, "bold"),
                        (span.italic, "italic"),
                        (span.small, "small"),
                        (*centered, "center"),
                        (*indent > 0, depth.as_str()),
                    ] {
                        if on {
                            tags.push(name);
                        }
                    }
                    buffer.insert_with_tags_by_name(&mut end, &span.text, &tags);
                }
            }
            Block::Rule => buffer.insert_with_tags_by_name(&mut end, "⁂", &["paragraph", "center"]),
            Block::Image(name) => {
                let texture =
                    images.get(name).and_then(|bytes| gdk::Texture::from_bytes(&glib::Bytes::from(bytes)).ok());
                let Some(texture) = texture else { continue };
                let anchor = buffer.create_child_anchor(&mut end);
                // As large as it is, but never wider than the text
                let (width, height) = (texture.width(), texture.height());
                let fit = (672. / f64::from(width)).min(900. / f64::from(height)).min(1.);
                let picture = gtk::Picture::for_paintable(&texture);
                picture.set_can_shrink(true);
                picture.set_size_request((f64::from(width) * fit) as i32, (f64::from(height) * fit) as i32);
                view.set_buffer(Some(&buffer));
                view.add_child_at_anchor(&picture, &anchor);
            }
        }
    }
    view.set_buffer(Some(&buffer));
}
