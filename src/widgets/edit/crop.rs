// Copyright (c) 2024-2026 Sophie Herold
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

//! Shows an resizable cropping selection

use std::cell::{Cell, OnceCell, RefCell};
use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use adw::{glib, gtk};
use glycin::{Operation, Operations};

use crate::deps::*;
use crate::editing::geometry::{self, Geometry};
use crate::editing::preview::EditingError;
use crate::util::ErrorType;
use crate::util::gettext::*;
use crate::util::root::ParentWindow;
use crate::widgets::LpImage;
use crate::widgets::edit::color_card::color_from_hex;
use crate::widgets::edit::frost::PageFade;
use crate::editing::markup::{Color, Tool};
use crate::widgets::edit::markup::{default_size, font_from_name, tool_from_name};
use crate::widgets::edit::{
    LpCenterSlider, LpEditAdjust, LpEditCropSelection, LpEditMarkup, LpFrost, LpMarkupCanvas,
    LpResizeDialog,
};

fn geometry_name(property: geometry::Property) -> &'static str {
    match property {
        geometry::Property::Straighten => "straighten",
        geometry::Property::Vertical => "vertical",
        geometry::Property::Horizontal => "horizontal",
    }
}

fn geometry_from_name(name: &str) -> Option<geometry::Property> {
    [
        geometry::Property::Straighten,
        geometry::Property::Vertical,
        geometry::Property::Horizontal,
    ]
    .into_iter()
    .find(|property| geometry_name(*property) == name)
}

/// Name shown next to the value of the checked geometry button
fn geometry_short_name(property: geometry::Property) -> String {
    match property {
        geometry::Property::Straighten => gettext("Straighten"),
        geometry::Property::Vertical => gettext("Vertical"),
        geometry::Property::Horizontal => gettext("Horizontal"),
    }
}

/// Degrees or percent of a geometry value, rounded like the label shows it
fn geometry_amount(property: geometry::Property, value: f64) -> i32 {
    match property {
        geometry::Property::Straighten => value * geometry::MAX_ANGLE,
        _ => value * 100.,
    }
    .round() as i32
}

/// Signed number with a proper minus sign, "+" only when asked for
fn signed_number(amount: i32, plus: bool) -> String {
    match amount {
        0 => "0".to_owned(),
        amount if amount < 0 => format!("−{}", amount.abs()),
        amount if plus => format!("+{amount}"),
        amount => amount.to_string(),
    }
}

/// Value of a geometry button, like "−3°" or "+12"
fn geometry_value_text(property: geometry::Property, value: f64) -> String {
    let amount = geometry_amount(property, value);
    match property {
        geometry::Property::Straighten => gettext_f(
            // Translators: Angle shown on the straighten button, {} is a number like "-3"; keep the degree sign
            "{}°",
            [signed_number(amount, false)],
        ),
        _ => signed_number(amount, true),
    }
}

/// Accessible name of a geometry button, like "Straighten, −3 degrees"
fn geometry_accessible_label(property: geometry::Property, value: f64) -> String {
    let amount = geometry_amount(property, value);
    match property {
        geometry::Property::Straighten => gettext_f(
            // Translators: Accessible name of the straighten button, {} is the angle
            "Straighten, {} degrees",
            [signed_number(amount, false)],
        ),
        geometry::Property::Vertical => gettext_f(
            // Translators: Accessible name of the vertical perspective button, {} is the amount
            "Vertical perspective, {}",
            [signed_number(amount, true)],
        ),
        geometry::Property::Horizontal => gettext_f(
            // Translators: Accessible name of the horizontal perspective button, {} is the amount
            "Horizontal perspective, {}",
            [signed_number(amount, true)],
        ),
    }
}

fn aspect_ratio_label(aspect_ratio: LpAspectRatio) -> String {
    match aspect_ratio {
        LpAspectRatio::Free => gettext("Free"),
        LpAspectRatio::Original => gettext("Original"),
        LpAspectRatio::Square => gettext("Square"),
        LpAspectRatio::R5to4 => "5:4".to_owned(),
        LpAspectRatio::R4to3 => "4:3".to_owned(),
        LpAspectRatio::R3to2 => "3:2".to_owned(),
        LpAspectRatio::R16to9 => "16:9".to_owned(),
    }
}

/// Aspect ratio modes that can be selected
#[derive(Debug, Clone, Copy, Default, glib::Enum, glib::Variant)]
#[enum_type(name = "LpAspectRatio")]
pub enum LpAspectRatio {
    #[default]
    Free,
    Original,
    /// 1.0
    Square,
    /// 1.25
    R5to4,
    /// 1.33
    R4to3,
    /// 1.5
    R3to2,
    /// 1.77
    R16to9,
}

#[derive(Debug, Clone, Copy, Default, glib::Enum, glib::Variant)]
#[enum_type(name = "LpOrientation")]
pub enum LpOrientation {
    #[default]
    Landscape,
    Portrait,
}

/// Zoom and the image point at the middle of the view
type ZoomPoint = (f64, (f64, f64));

mod imp {
    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate, glib::Properties)]
    #[properties(wrapper_type = super::LpEditCrop)]
    #[template(file = "crop.ui")]
    pub struct LpEditCrop {
        #[template_child]
        pub(super) image: TemplateChild<LpImage>,
        #[template_child]
        pub(super) selection: TemplateChild<LpEditCropSelection>,
        #[template_child]
        canvas: TemplateChild<gtk::Overlay>,
        #[template_child]
        mode_stack: TemplateChild<gtk::Stack>,
        #[template_child]
        pub(super) adjust: TemplateChild<LpEditAdjust>,
        #[template_child]
        pub(super) markup: TemplateChild<LpEditMarkup>,
        #[template_child]
        pub(super) markup_canvas: TemplateChild<LpMarkupCanvas>,
        #[template_child]
        pub(super) size_label: TemplateChild<gtk::Label>,
        #[template_child]
        aspect_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        aspect_content: TemplateChild<adw::ButtonContent>,
        #[template_child]
        geometry_page: TemplateChild<gtk::Box>,
        #[template_child]
        aspect_page: TemplateChild<gtk::Box>,
        #[template_child]
        geometry_button: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        top_grid: TemplateChild<gtk::Grid>,
        /// Markup's options column, at the right edge in Markup only
        markup_side: adw::Bin,
        #[template_child]
        action_row: TemplateChild<gtk::CenterBox>,
        #[template_child]
        aspect_ratio_buttons: TemplateChild<gtk::Box>,
        #[template_child]
        geometry_slider: TemplateChild<LpCenterSlider>,
        #[template_child]
        geometry_straighten: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        geometry_straighten_name: TemplateChild<gtk::Label>,
        #[template_child]
        geometry_straighten_value: TemplateChild<gtk::Label>,
        #[template_child]
        geometry_vertical: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        geometry_vertical_name: TemplateChild<gtk::Label>,
        #[template_child]
        geometry_vertical_value: TemplateChild<gtk::Label>,
        #[template_child]
        geometry_horizontal: TemplateChild<gtk::ToggleButton>,
        #[template_child]
        geometry_horizontal_name: TemplateChild<gtk::Label>,
        #[template_child]
        geometry_horizontal_value: TemplateChild<gtk::Label>,
        /// Slider shown for straightening or perspective
        geometry_property: Cell<Option<geometry::Property>>,
        geometry_handler: OnceCell<glib::SignalHandlerId>,
        /// Fades between the geometry rows and the aspect ratios
        top_fade: PageFade,
        /// Hides the grid shown while the geometry changes
        grid_timeout: RefCell<Option<glib::SourceId>>,

        #[property(get, construct_only)]
        original_image: OnceCell<LpImage>,

        #[property(get, set)]
        child: OnceCell<gtk::Widget>,

        /// Active editing view: `crop`, `adjust` or `markup`
        #[property(get, set = Self::set_mode, explicit_notify)]
        mode: RefCell<String>,

        /// Markup tool in use, and the size factor each tool used last
        tool_name: RefCell<String>,
        tool_sizes: RefCell<std::collections::HashMap<String, f64>>,
        /// Colour swatch each tool was last used with
        tool_colors: RefCell<std::collections::HashMap<String, String>>,

        /// Pointer position, for zooming with the scroll wheel
        pointer: Cell<Option<(f64, f64)>>,
        /// Zoom level when a pinch started
        pinch_zoom: Cell<f64>,
        /// Zooms the picture so the crop fills the view
        pub(super) crop_zoom: OnceCell<adw::TimedAnimation>,
        /// Zoom and image point at the middle of the view, at the start and
        /// end of `crop_zoom`
        crop_zoom_path: Cell<(ZoomPoint, ZoomPoint)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for LpEditCrop {
        const NAME: &'static str = "LpEditCrop";
        type Type = super::LpEditCrop;
        type ParentType = adw::Bin;

        fn class_init(klass: &mut Self::Class) {
            LpEditAdjust::static_type();
            LpEditMarkup::static_type();
            LpMarkupCanvas::static_type();
            LpFrost::static_type();
            Self::bind_template(klass);

            klass.install_action("edit-crop.mirror-horizontally", None, |obj, _, _| {
                obj.imp().apply_mirror_horizontally();
            });
            klass.install_action("edit-crop.mirror-vertically", None, |obj, _, _| {
                obj.imp().apply_mirror_vertically()
            });
            klass.install_action("edit-crop.rotate-cw", None, |obj, _, _| {
                obj.imp().apply_rotate_cw()
            });
            klass.install_action("edit-crop.rotate-ccw", None, |obj, _, _| {
                obj.imp().apply_rotate_ccw()
            });
            klass.install_action("edit-crop.reset", None, |obj, _, _| {
                obj.handle_error(obj.imp().apply_reset())
            });
            klass.install_action("edit-crop.resize", None, |obj, _, _| {
                obj.imp().show_resize_dialog()
            });
            klass.install_action("edit-crop.apply-crop", None, |obj, _, _| {
                obj.imp().apply_crop()
            });

            klass.add_shortcut(
                &gtk::Shortcut::builder()
                    .action(&gtk::NamedAction::new("edit-crop.mirror-horizontally"))
                    .trigger(&gtk::KeyvalTrigger::new(
                        gdk::Key::H,
                        gdk::ModifierType::NO_MODIFIER_MASK,
                    ))
                    .build(),
            );

            klass.add_shortcut(
                &gtk::Shortcut::builder()
                    .action(&gtk::NamedAction::new("edit-crop.mirror-vertically"))
                    .trigger(&gtk::KeyvalTrigger::new(
                        gdk::Key::V,
                        gdk::ModifierType::NO_MODIFIER_MASK,
                    ))
                    .build(),
            );

            klass.add_shortcut(
                &gtk::Shortcut::builder()
                    .action(&gtk::NamedAction::new("edit-crop.rotate-cw"))
                    .trigger(&gtk::KeyvalTrigger::new(
                        gdk::Key::R,
                        gdk::ModifierType::CONTROL_MASK,
                    ))
                    .build(),
            );

            klass.add_shortcut(
                &gtk::Shortcut::builder()
                    .action(&gtk::NamedAction::new("edit-crop.rotate-ccw"))
                    .trigger(&gtk::KeyvalTrigger::new(
                        gdk::Key::R,
                        gdk::ModifierType::CONTROL_MASK.union(gdk::ModifierType::SHIFT_MASK),
                    ))
                    .build(),
            );

            klass.add_shortcut(
                &gtk::Shortcut::builder()
                    .action(&gtk::NamedAction::new("edit-crop.apply-crop"))
                    .trigger(&gtk::KeyvalTrigger::new(
                        gdk::Key::Return,
                        gdk::ModifierType::CONTROL_MASK,
                    ))
                    .build(),
            );
        }

        fn instance_init(obj: &glib::subclass::InitializingObject<Self>) {
            obj.init_template();
        }
    }

    #[glib::derived_properties]
    impl ObjectImpl for LpEditCrop {
        fn constructed(&self) {
            self.parent_constructed();

            let obj = &*self.obj();

            obj.child().set_parent(obj);

            self.image.duplicate_from(&obj.original_image());
            // Same colour as the editor's canvas
            // The canvas colour, dark or light like the rest of the app
            let canvas = |dark: bool| {
                if dark {
                    gdk::RGBA::new(0.059, 0.059, 0.067, 1.)
                } else {
                    gdk::RGBA::new(0.98, 0.98, 0.984, 1.)
                }
            };
            let style = adw::StyleManager::default();
            self.image.set_fixed_background_color(Some(canvas(style.is_dark())));
            let image = self.image.downgrade();
            style.connect_dark_notify(move |style| {
                if let Some(image) = image.upgrade() {
                    image.set_fixed_background_color(Some(canvas(style.is_dark())));
                }
            });
            self.setup_zoom();

            // Markup's options stand upright at the right, not over the tools
            let side = self.markup.side_panel();
            side.unparent();
            self.markup_side.set_child(Some(&side));
            self.markup_side.set_halign(gtk::Align::End);
            self.markup_side.set_valign(gtk::Align::Center);
            self.markup_side.set_margin_end(10);
            self.markup_side.set_visible(false);
            self.canvas.add_overlay(&self.markup_side);

            let actions = gio::SimpleActionGroup::new();
            actions.add_action(&gio::PropertyAction::new(
                "aspect-ratio",
                &*self.selection,
                "aspect_ratio",
            ));
            actions.add_action(&gio::PropertyAction::new(
                "orientation",
                &*self.selection,
                "orientation",
            ));

            let geometry_action = gio::SimpleAction::new_stateful(
                "geometry",
                Some(glib::VariantTy::STRING),
                &geometry_name(geometry::Property::Straighten).to_variant(),
            );
            geometry_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, target| {
                    if let Some(name) = target.and_then(|x| x.get::<String>())
                        && let Some(property) = geometry_from_name(&name)
                    {
                        action.set_state(&name.to_variant());
                        let imp = obj.imp();
                        imp.geometry_property.set(Some(property));
                        imp.sync_geometry();
                        if let Some(edit_window) = obj.try_edit_window() {
                            edit_window.end_coalescing();
                        }
                    }
                }
            ));
            actions.add_action(&geometry_action);

            obj.insert_action_group("edit-crop", Some(&actions));

            self.geometry_property
                .set(Some(geometry::Property::Straighten));
            let handler = self.geometry_slider.connect_value_notify(glib::clone!(
                #[weak]
                obj,
                move |slider| obj.imp().geometry_slider_changed(slider.value())
            ));
            self.geometry_handler.set(handler).unwrap();
            self.sync_geometry();

            // Matches the tool action's first state
            self.tool_name.replace("brush".to_owned());
            let markup_actions = gio::SimpleActionGroup::new();
            let tool_action = gio::SimpleAction::new_stateful(
                "tool",
                Some(glib::VariantTy::STRING),
                &"brush".to_variant(),
            );
            tool_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, target| {
                    if let Some(name) = target.and_then(|x| x.get::<String>())
                        && let Some(tool) = tool_from_name(&name)
                    {
                        action.set_state(&name.to_variant());
                        let imp = obj.imp();
                        imp.markup_canvas.set_tool(tool);
                        imp.markup.set_tool(tool);
                        imp.tool_name.replace(name.clone());
                        imp.sync_markup_metrics();
                        // Each tool keeps its own width or size
                        let factor = imp
                            .tool_sizes
                            .borrow()
                            .get(&name)
                            .copied()
                            .unwrap_or_else(|| default_size(tool));
                        let _ = obj.activate_action("edit-markup.size", Some(&factor.to_variant()));
                        // Each tool keeps its own colour, starting from its usual one
                        let remembered = imp.tool_colors.borrow().get(&name).cloned();
                        let color = remembered.or_else(|| match tool {
                            Tool::Highlighter => Some("yellow".to_owned()),
                            Tool::Arrow | Tool::Rectangle | Tool::Ellipse => Some("red".to_owned()),
                            Tool::Text => {
                                // Black text on a white box: the box takes the colour
                                imp.markup.set_custom_color(Color::rgb(0xff, 0xff, 0xff));
                                let _ = obj.activate_action("edit-markup.text-background", None);
                                Some("custom".to_owned())
                            }
                            _ => None,
                        });
                        if let Some(color) = color {
                            let _ = obj.activate_action("edit-markup.color", Some(&color.to_variant()));
                        }
                    }
                }
            ));
            markup_actions.add_action(&tool_action);

            let color_action = gio::SimpleAction::new_stateful(
                "color",
                Some(glib::VariantTy::STRING),
                &"blue".to_variant(),
            );
            color_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, target| {
                    if let Some(name) = target.and_then(|x| x.get::<String>())
                        && let Some(color) = obj.imp().markup.color(&name)
                    {
                        action.set_state(&name.to_variant());
                        let imp = obj.imp();
                        imp.markup_canvas.set_color(color);
                        imp.markup.show_color(&name);
                        let tool = imp.tool_name.borrow().clone();
                        imp.tool_colors.borrow_mut().insert(tool, name.clone());
                        // The custom colour card stays open while it is used
                        if name != "custom" {
                            imp.markup.close_colors();
                        }
                    }
                }
            ));
            markup_actions.add_action(&color_action);

            let fill_action = gio::SimpleAction::new_stateful(
                "fill",
                Some(glib::VariantTy::STRING),
                &"outline".to_variant(),
            );
            fill_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, target| {
                    if let Some(name) = target.and_then(|x| x.get::<String>()) {
                        obj.imp().markup_canvas.set_filled(name == "filled");
                        obj.imp().markup.show_fill(name == "filled");
                        action.set_state(&name.to_variant());
                    }
                }
            ));
            markup_actions.add_action(&fill_action);

            // Blurs pixelated instead, switched on and off
            let pixelate_action = gio::SimpleAction::new_stateful("pixelate", None, &false.to_variant());
            pixelate_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, _| {
                    let on = !action.state().and_then(|x| x.get::<bool>()).unwrap_or(false);
                    obj.imp().markup_canvas.set_blur_pixelate(on);
                    action.set_state(&on.to_variant());
                }
            ));
            markup_actions.add_action(&pixelate_action);

            // Size factor of new shapes and text, from the slider
            let size_action = gio::SimpleAction::new_stateful(
                "size",
                Some(glib::VariantTy::DOUBLE),
                &1_f64.to_variant(),
            );
            size_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, target| {
                    if let Some(factor) = target.and_then(|x| x.get::<f64>())
                        && factor > 0.
                    {
                        let imp = obj.imp();
                        imp.markup_canvas.set_size_factor(factor);
                        action.set_state(&factor.to_variant());
                        imp.markup.show_size(factor);
                        let tool = imp.tool_name.borrow().clone();
                        imp.tool_sizes.borrow_mut().insert(tool, factor);
                    }
                }
            ));
            markup_actions.add_action(&size_action);
            // The brush, the first tool, starts at its own size. After
            // construction, since the canvas looks up this widget
            glib::idle_add_local_once(glib::clone!(
                #[weak]
                size_action,
                move || size_action.activate(Some(&default_size(Tool::Brush).to_variant()))
            ));

            let font_action = gio::SimpleAction::new_stateful(
                "font",
                Some(glib::VariantTy::STRING),
                &"sans".to_variant(),
            );
            font_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, target| {
                    if let Some(name) = target.and_then(|x| x.get::<String>())
                        && let Some(font) = font_from_name(&name)
                    {
                        obj.imp().markup_canvas.set_font(font);
                        action.set_state(&name.to_variant());
                        obj.imp().markup.show_font(&name);
                    }
                }
            ));
            markup_actions.add_action(&font_action);

            let text_background_action =
                gio::SimpleAction::new_stateful("text-background", None, &false.to_variant());
            text_background_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |action, _| {
                    let background = !action
                        .state()
                        .and_then(|x| x.get::<bool>())
                        .unwrap_or(false);
                    obj.imp().markup_canvas.set_text_background(background);
                    action.set_state(&background.to_variant());
                }
            ));
            markup_actions.add_action(&text_background_action);

            let pick_color_action = gio::SimpleAction::new("pick-color", None);
            pick_color_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, _| obj.imp().markup_canvas.start_color_pick()
            ));
            markup_actions.add_action(&pick_color_action);

            // Colour taken from the image, as hex
            let picked_color_action =
                gio::SimpleAction::new("picked-color", Some(glib::VariantTy::STRING));
            picked_color_action.connect_activate(glib::clone!(
                #[weak]
                obj,
                move |_, target| {
                    if let Some(color) = target
                        .and_then(|x| x.get::<String>())
                        .and_then(|x| color_from_hex(&x))
                    {
                        obj.imp().markup.set_custom_color(color);
                    }
                }
            ));
            markup_actions.add_action(&picked_color_action);
            obj.insert_action_group("edit-markup", Some(&markup_actions));
            self.markup.show_color("blue");
            // The straighten and aspect buttons each open their pill above
            // the tools; with neither, the picture has the room
            self.top_fade.show_now(
                &[
                    self.geometry_page.clone().upcast(),
                    self.aspect_page.clone().upcast(),
                ],
                None,
            );
            self.top_grid.set_visible(false);
            self.aspect_button.connect_toggled(glib::clone!(
                #[weak]
                obj,
                move |button| {
                    let imp = obj.imp();
                    if button.is_active() {
                        imp.geometry_button.set_active(false);
                    }
                    imp.show_top_pill();
                }
            ));
            self.geometry_button.connect_toggled(glib::clone!(
                #[weak]
                obj,
                move |button| {
                    let imp = obj.imp();
                    if button.is_active() {
                        imp.aspect_button.set_active(false);
                    }
                    imp.show_top_pill();
                }
            ));
            // Escape closes the ratios or the markup pills before it would close the editor
            // (the editor asks `close_transient` first as well, for when the focus is elsewhere)
            let escape = gtk::EventControllerKey::new();
            escape.connect_key_pressed(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |_, key, _, modifiers| {
                    if key == gdk::Key::Escape
                        && modifiers.is_empty()
                        && obj.imp().close_transient()
                    {
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                }
            ));
            obj.add_controller(escape);

            // Picking the ratio that is already chosen goes back as well
            let mut child = self.aspect_ratio_buttons.first_child();
            while let Some(widget) = child {
                if let Some(button) = widget.downcast_ref::<gtk::ToggleButton>()
                    && button.action_name().as_deref() == Some("edit-crop.aspect-ratio")
                {
                    button.connect_clicked(glib::clone!(
                        #[weak]
                        obj,
                        move |_| obj.imp().close_aspect()
                    ));
                }
                child = widget.next_sibling();
            }

            self.selection.connect_aspect_ratio_notify(glib::clone!(
                #[weak]
                obj,
                move |selection| {
                    let imp = obj.imp();
                    imp.aspect_content
                        .set_label(&aspect_ratio_label(selection.aspect_ratio()));
                    // Picking a ratio goes back to the geometry controls
                    imp.close_aspect();
                }
            ));

            for property in ["crop-x", "crop-y", "crop-width", "crop-height"] {
                self.selection.connect_notify_local(
                    Some(property),
                    glib::clone!(
                        #[weak]
                        obj,
                        move |_, _| obj.update_size_label()
                    ),
                );
            }

            obj.imp().set_reset_enabled(false);

            self.selection.connect_cropped_notify(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    obj.imp().set_reset_enabled(obj.imp().is_reset_enabled());
                }
            ));

            self.selection.connect_orientation_notify(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    obj.imp().asepect_ratio_orientation_changed();
                }
            ));
        }

        fn dispose(&self) {
            self.obj().child().unparent();
        }
    }

    impl WidgetImpl for LpEditCrop {
        /// The pills float over the picture, so the window never gets
        /// smaller than them plus some picture
        fn measure(&self, orientation: gtk::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let (minimum, natural, _, _) = self.parent_measure(orientation, for_size);
            let pills = self.pills_size(orientation, -1);
            let needed = match orientation {
                gtk::Orientation::Horizontal => pills + 24,
                // Undo pill above, margin below and room for the picture
                _ => pills + 12 + 40 + 120,
            };
            (minimum.max(needed), natural.max(needed), -1, -1)
        }

        fn root(&self) {
            self.parent_root();
            let obj = self.obj();

            // Select correct orientation based on aspect ratio
            obj.handle_error(self.apply_reset());
        }
    }
    impl BinImpl for LpEditCrop {}

    impl LpEditCrop {
        /// Room the pills at the bottom ask for, so all their buttons show.
        /// The aspect ratios scroll; markup always reserves its options row,
        /// so the picture does not jump when the row shows or hides.
        pub(super) fn pills_size(&self, orientation: gtk::Orientation, for_size: i32) -> i32 {
            match self.mode_stack.visible_child_name().as_deref() {
                Some("crop") if orientation == gtk::Orientation::Horizontal => {
                    let (_, geometry, _, _) = self.geometry_page.measure(orientation, -1);
                    let (_, action, _, _) = self.action_row.measure(orientation, -1);
                    geometry.max(action)
                }
                Some("markup") if orientation == gtk::Orientation::Horizontal => {
                    // The page itself, as the stack is smaller while it fades
                    let (_, natural, _, _) = self.markup.measure(orientation, -1);
                    natural
                }
                // With the margin below, as the stack's own size has it
                Some("markup") => self.markup.reserved_height(for_size) + self.mode_stack.margin_bottom(),
                _ => self.mode_stack.measure(orientation, for_size).1,
            }
        }

        /// Goes back from the aspect ratios to the geometry controls. The
        /// focus follows if it was on a ratio, which is about to fade out.
        fn close_aspect(&self) {
            let inside = self
                .obj()
                .root()
                .and_then(|root| root.focus())
                .is_some_and(|focus| focus.is_ancestor(&*self.aspect_page));
            if inside {
                self.aspect_button.grab_focus();
            }
            self.aspect_button.set_active(false);
        }

        /// Closes the aspect ratios, the markup colours, or the
        /// colour picking, whichever is open. Returns whether one was.
        pub(super) fn close_transient(&self) -> bool {
            if self.aspect_button.is_active() {
                self.aspect_button.set_active(false);
                self.aspect_button.grab_focus();
                true
            } else if self.mode.borrow().as_str() == "markup" {
                if self.markup.close_pills() {
                    true
                } else if self.markup_canvas.is_picking() {
                    self.markup_canvas.cancel_color_pick();
                    true
                } else {
                    false
                }
            } else {
                false
            }
        }

        /// Tells the markup options the size of new shapes and the zoom
        pub(super) fn sync_markup_metrics(&self) {
            let name = self.tool_name.borrow().clone();
            if let Some(tool) = tool_from_name(&name)
                && let Some((base, scale)) = self.markup_canvas.size_metrics(tool)
            {
                self.markup.set_metrics(base, scale);
            }
        }

        /// Pinch, Ctrl+scroll and scrolling move the picture in Adjust and
        /// Markup; Crop always shows the whole picture
        fn setup_zoom(&self) {
            let obj = self.obj();

            // Without an adjustment that redraws, panning would not show
            self.image
                .set_property("hadjustment", gtk::Adjustment::default());
            self.image
                .set_property("vadjustment", gtk::Adjustment::default());
            for adjustment in [self.image.hadj(), self.image.vadj()] {
                adjustment.connect_value_changed(glib::clone!(
                    #[weak]
                    obj,
                    move |_| {
                        let imp = obj.imp();
                        imp.markup_canvas.queue_draw();
                        // The selection and its grid are placed from the
                        // scroll position
                        imp.selection.queue_allocate();
                        imp.selection.queue_draw();
                    }
                ));
            }
            self.image.connect_zoom_notify(glib::clone!(
                #[weak]
                obj,
                move |_| {
                    let imp = obj.imp();
                    imp.markup_canvas.queue_draw();
                    // The previews show the thickness on the screen
                    imp.sync_markup_metrics();
                    // Best fit changes when the pills change height
                    if !imp.selection.cropped() {
                        imp.selection.reset();
                    }
                    imp.selection.queue_allocate();
                }
            ));

            // Best fit keeps the picture clear of the pills at the bottom,
            // and of the editor's undo pill at the top, which is 36 px high
            // with 12 px above it
            self.canvas.connect_get_child_position(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                None,
                move |canvas, widget| {
                    let imp = obj.imp();
                    if widget == imp.mode_stack.upcast_ref::<gtk::Widget>() {
                        // The stack is centred, so it gets its natural size
                        let (_, width, _, _) = widget.measure(gtk::Orientation::Horizontal, -1);
                        let pills =
                            imp.pills_size(gtk::Orientation::Vertical, width.min(canvas.width()));
                        // The picture ends above the tools, which float
                        // over it only once it is zoomed in; in Crop it
                        // also stays clear of the other edges, so the
                        // handles there are easy to grab
                        let insets = if imp.mode.borrow().as_str() == "crop" {
                            (8., 8., 8., pills as f64 + 12.)
                        } else {
                            // Markup's options stand beside it; it stays in
                            // the middle where there is room
                            let side = if imp.mode.borrow().as_str() == "markup" {
                                f64::from(imp.markup.side_width() + 2 * imp.markup_side.margin_end())
                            } else {
                                0.
                            };
                            let left = if canvas.width() >= 600 { side } else { 0. };
                            // As far above the tools as they are from the
                            // window's edge
                            (left, 0., side, f64::from(pills + imp.mode_stack.margin_bottom()))
                        };
                        imp.image.set_fit_insets(insets);
                    }
                    None
                }
            ));

            let motion = gtk::EventControllerMotion::new();
            motion.connect_motion(glib::clone!(
                #[weak]
                obj,
                move |_, x, y| obj.imp().pointer.set(Some((x, y)))
            ));
            motion.connect_leave(glib::clone!(
                #[weak]
                obj,
                move |_| obj.imp().pointer.set(None)
            ));
            self.canvas.add_controller(motion);

            let scroll =
                gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
            scroll.set_propagation_phase(gtk::PropagationPhase::Capture);
            scroll.connect_scroll(glib::clone!(
                #[weak]
                obj,
                #[upgrade_or]
                glib::Propagation::Proceed,
                move |controller, dx, dy| obj.imp().scroll(controller, dx, dy)
            ));
            self.canvas.add_controller(scroll);

            let pinch = gtk::GestureZoom::new();
            pinch.set_propagation_phase(gtk::PropagationPhase::Capture);
            pinch.connect_begin(glib::clone!(
                #[weak]
                obj,
                move |gesture, _| {
                    let imp = obj.imp();
                    // Stops the markup tools from drawing with two fingers
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                    imp.stop_crop_zoom();
                    imp.pinch_zoom.set(imp.image.zoom());
                }
            ));
            pinch.connect_scale_changed(glib::clone!(
                #[weak]
                obj,
                move |gesture, scale| {
                    let imp = obj.imp();
                    if let Some(center) = gesture.bounding_box_center() {
                        imp.zoom_at(imp.pinch_zoom.get() * scale, center);
                    }
                }
            ));
            self.canvas.add_controller(pinch);
        }

        /// Scrolling over the pills is for their sliders and buttons
        fn pointer_over_pills(&self) -> bool {
            self.pointer.get().is_some_and(|(x, y)| {
                self.canvas
                    .pick(x, y, gtk::PickFlags::DEFAULT)
                    .is_some_and(|widget| widget.is_ancestor(&*self.mode_stack))
            })
        }

        pub(super) fn stop_crop_zoom(&self) {
            if let Some(animation) = self.crop_zoom.get() {
                animation.pause();
            }
        }

        /// Zooms with the image point under `position` staying in place,
        /// never below best fit
        fn zoom_at(&self, zoom: f64, position: (f64, f64)) {
            self.stop_crop_zoom();
            let zoom = zoom.max(self.image.best_fit_zoom());
            self.image.zoom_at(zoom, position);
        }

        fn scroll(
            &self,
            controller: &gtk::EventControllerScroll,
            dx: f64,
            dy: f64,
        ) -> glib::Propagation {
            if self.pointer_over_pills() {
                return glib::Propagation::Proceed;
            }

            let wheel = controller.unit() == gdk::ScrollUnit::Wheel;
            // In the crop view the mouse wheel zooms, like in the viewer
            let crop_wheel = wheel && self.mode.borrow().as_str() == "crop";
            if crop_wheel
                || controller
                    .current_event_state()
                    .contains(gdk::ModifierType::CONTROL_MASK)
            {
                let factor = if wheel {
                    1.25_f64.powf(-dy)
                } else {
                    (1. - dy / 200.).max(0.1)
                };
                let center = (
                    self.image.width() as f64 / 2.,
                    self.image.height() as f64 / 2.,
                );
                let position = self.pointer.get().unwrap_or(center);
                self.zoom_at(self.image.zoom() * factor, position);
                return glib::Propagation::Stop;
            }

            if self.image.is_best_fit() {
                return glib::Propagation::Proceed;
            }
            // Wheel steps are lines, touchpads give pixels
            let step = if wheel { 48. } else { 1. };
            let hadj = self.image.hadj();
            let vadj = self.image.vadj();
            hadj.set_value((hadj.value() + dx * step).clamp(0., hadj.upper() - hadj.page_size()));
            vadj.set_value((vadj.value() + dy * step).clamp(0., vadj.upper() - vadj.page_size()));
            glib::Propagation::Stop
        }

        fn reset_selection(&self) {
            self.selection.reset();
        }

        pub(super) fn apply_crop(&self) {
            // The selection is hidden and not kept up to date in other views
            if self.mode.borrow().as_str() != "crop" {
                return;
            }

            if let Some((x, y, width, height)) = self.selection.crop_area_image_coord() {
                // Rounding can put the selection a pixel outside the image
                let (image_width, image_height) = self.image.image_size();
                let x = x.min(image_width.max(1) as u32 - 1);
                let y = y.min(image_height.max(1) as u32 - 1);
                let width = width.clamp(1, image_width as u32 - x);
                let height = height.clamp(1, image_height as u32 - y);

                self.add_operation(Operation::Clip((x, y, width, height)));

                self.reset_selection();
                self.zoom_best_fit();
            }
        }

        /// Middle of the space the pills and the undo pill leave free
        fn view_center(&self) -> (f64, f64) {
            let (left, top, right, bottom) = self.image.fit_insets();
            (
                left + (self.image.width() as f64 - left - right) / 2.,
                top + (self.image.height() as f64 - top - bottom) / 2.,
            )
        }

        /// Zoom and image point at the middle of the view
        fn view_state(&self) -> (f64, (f64, f64)) {
            (
                self.image.zoom(),
                self.image.widget_to_img_coord(self.view_center()),
            )
        }

        /// Shows the image point `point` at the middle of the view
        fn show_view_state(&self, (zoom, point): (f64, (f64, f64))) {
            let center = self.view_center();
            self.image
                .zoom_at(zoom.max(self.image.best_fit_zoom()), center);
            let (x, y) = self.image.img_to_widget_coord(point);
            let hadj = self.image.hadj();
            let vadj = self.image.vadj();
            hadj.set_value(
                (hadj.value() + x - center.0).clamp(0., (hadj.upper() - hadj.page_size()).max(0.)),
            );
            vadj.set_value(
                (vadj.value() + y - center.1).clamp(0., (vadj.upper() - vadj.page_size()).max(0.)),
            );
        }

        fn crop_zoom(&self) -> &adw::TimedAnimation {
            self.crop_zoom.get_or_init(|| {
                let obj = self.obj();
                adw::TimedAnimation::builder()
                    .duration(250)
                    .value_from(0.)
                    .value_to(1.)
                    .easing(adw::Easing::EaseOutCubic)
                    .widget(&*obj)
                    .target(&adw::CallbackAnimationTarget::new(glib::clone!(
                        #[weak]
                        obj,
                        move |t| {
                            let imp = obj.imp();
                            let ((zoom0, (x0, y0)), (zoom1, (x1, y1))) = imp.crop_zoom_path.get();
                            // Even steps in zoom feel even
                            let zoom = zoom0 * (zoom1 / zoom0).powf(t);
                            imp.show_view_state((zoom, (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t)));
                        }
                    )))
                    .build()
            })
        }

        /// Zooms so the crop selection fills the view, or back to the whole
        /// picture without one
        pub(super) fn zoom_to_crop(&self) {
            if self.mode.borrow().as_str() != "crop" {
                return;
            }
            let Some((x, y, width, height)) = self.selection.crop_area_image_coord() else {
                self.zoom_best_fit();
                return;
            };
            let (left, top, right, bottom) = self.image.fit_insets();
            let available_width = self.image.width() as f64 - left - right;
            let available_height = self.image.height() as f64 - top - bottom;
            let scale = self.image.img_to_draw_coord((1., 1.)).0;
            if width == 0 || height == 0 || scale <= 0. {
                return;
            }
            let fill = (available_width / width as f64).min(available_height / height as f64);
            let zoom = self.image.zoom() * fill / scale;
            let target = (
                zoom.max(self.image.best_fit_zoom()),
                (x as f64 + width as f64 / 2., y as f64 + height as f64 / 2.),
            );
            self.crop_zoom_path.set((self.view_state(), target));
            let animation = self.crop_zoom();
            animation.pause();
            animation.play();
        }

        pub(super) fn zoom_best_fit(&self) {
            if let Some(animation) = self.crop_zoom.get() {
                animation.pause();
            }
            if !self.image.is_best_fit() {
                self.image.zoom_best_fit();
            }
        }

        fn apply_mirror_horizontally(&self) {
            self.apply_crop();
            self.add_operation(Operation::MirrorHorizontally);

            self.reset_selection();
        }

        fn apply_mirror_vertically(&self) {
            self.apply_crop();
            self.add_operation(Operation::MirrorVertically);

            self.reset_selection();
        }

        fn apply_rotate_cw(&self) {
            self.apply_crop();
            self.add_operation(Operation::Rotate(gufo::common::orientation::Rotation::_270));

            self.reset_selection();
        }

        fn apply_rotate_ccw(&self) {
            self.apply_crop();
            self.add_operation(Operation::Rotate(gufo::common::orientation::Rotation::_90));

            self.reset_selection();
        }

        /// Undo all operations that can be done in this window
        fn apply_reset(&self) -> Result<(), EditingError> {
            let obj = self.obj();

            self.image
                .set_operations(Some(Arc::new(Operations::new(Vec::new()))))?;

            obj.edit_window().reset_crop_view();
            self.reset_selection();
            self.zoom_best_fit();

            let res = self.obj().activate_action(
                "edit-crop.aspect-ratio",
                Some(&LpAspectRatio::default().to_variant()),
            );
            if let Err(err) = res {
                tracing::error!("Failed to call action edit-crop.aspect-ratio: {err}");
            }

            let (w, h) = self.image.image_size();
            let orientation = if h > w {
                LpOrientation::Portrait
            } else {
                LpOrientation::Landscape
            };
            let res = self
                .obj()
                .activate_action("edit-crop.orientation", Some(&orientation.to_variant()));
            if let Err(err) = res {
                tracing::error!("Failed to call action edit-crop.orientation: {err}");
            }

            self.set_reset_enabled(false);

            Ok(())
        }

        fn add_operation(&self, operation: Operation) {
            let obj = self.obj();

            let edit_window = obj.edit_window();
            edit_window.add_operation(operation);
            let res = self.image.set_operations(edit_window.operations());

            if res.is_err() {
                obj.handle_error(res);
                // Back to the set of hopefully working operations
                edit_window.discard_last_change();
            } else {
                obj.imp().set_reset_enabled(true);
            }
        }

        /// Shows the straightening or perspective of the selected slider,
        /// as seen after rotating and flipping
        pub(super) fn sync_geometry(&self) {
            let Some(property) = self.geometry_property.get() else {
                return;
            };
            let edit_window = self.obj().try_edit_window();
            let view = edit_window
                .as_ref()
                .map(|x| x.geometry().to_view(x.operations().as_deref()))
                .unwrap_or_default();

            let value = view.get(property);
            let handler = self.geometry_handler.get().unwrap();
            self.geometry_slider.block_signal(handler);
            self.geometry_slider.set_value(value);
            self.geometry_slider.unblock_signal(handler);

            for (button, name, label, property) in [
                (
                    &*self.geometry_straighten,
                    &*self.geometry_straighten_name,
                    &*self.geometry_straighten_value,
                    geometry::Property::Straighten,
                ),
                (
                    &*self.geometry_vertical,
                    &*self.geometry_vertical_name,
                    &*self.geometry_vertical_value,
                    geometry::Property::Vertical,
                ),
                (
                    &*self.geometry_horizontal,
                    &*self.geometry_horizontal_name,
                    &*self.geometry_horizontal_value,
                    geometry::Property::Horizontal,
                ),
            ] {
                let value = view.get(property);
                let checked = self.geometry_property.get() == Some(property);
                name.set_label(&geometry_short_name(property));
                name.set_visible(checked);
                label.set_label(&geometry_value_text(property, value));
                if geometry_amount(property, value) == 0 {
                    label.add_css_class("dimmed");
                } else {
                    label.remove_css_class("dimmed");
                }
                button.update_property(&[gtk::accessible::Property::Label(
                    &geometry_accessible_label(property, value),
                )]);
                if checked {
                    self.geometry_slider
                        .update_relation(&[gtk::accessible::Relation::LabelledBy(&[
                            button.upcast_ref::<gtk::Accessible>(),
                        ])]);
                }
            }
        }

        fn geometry_slider_changed(&self, value: f64) {
            let Some(property) = self.geometry_property.get() else {
                return;
            };
            let obj = self.obj();
            let Some(edit_window) = obj.try_edit_window() else {
                return;
            };

            let operations = edit_window.operations();
            let mut view = edit_window.geometry().to_view(operations.as_deref());
            view.set(property, value);
            let geometry = Geometry::from_view(view, operations.as_deref());
            edit_window.change_geometry(geometry, Some(property));

            // A grid helps to line things up while the slider moves
            self.selection.set_grid(true);
            if let Some(source) = self.grid_timeout.take() {
                source.remove();
            }
            let source = glib::timeout_add_local_once(
                std::time::Duration::from_millis(800),
                glib::clone!(
                    #[weak]
                    obj,
                    move || {
                        let imp = obj.imp();
                        imp.grid_timeout.take();
                        imp.selection.set_grid(false);
                    }
                ),
            );
            self.grid_timeout.replace(Some(source));
        }

        /// Enables "Reset"
        pub(super) fn set_reset_enabled(&self, enabled: bool) {
            self.obj().action_set_enabled("edit-crop.reset", enabled);
        }

        /// Shows the straighten controls or the aspect ratios above the
        /// tools, whichever button is on, or neither
        fn show_top_pill(&self) {
            let target = if self.aspect_button.is_active() {
                Some(1)
            } else if self.geometry_button.is_active() {
                Some(0)
            } else {
                None
            };
            // The row takes room only while a pill shows, so the picture
            // has it otherwise
            if target.is_some() {
                self.top_grid.set_visible(true);
            }
            let obj = self.obj().downgrade();
            self.top_fade.show(
                &[
                    self.geometry_page.clone().upcast(),
                    self.aspect_page.clone().upcast(),
                ],
                target,
                move || {
                    if let Some(obj) = obj.upgrade() {
                        let imp = obj.imp();
                        if !imp.aspect_button.is_active() && !imp.geometry_button.is_active() {
                            imp.top_grid.set_visible(false);
                        }
                    }
                },
            );
        }

        pub(super) fn is_reset_enabled(&self) -> bool {
            let edit_window = self.obj().edit_window();
            edit_window.operations().is_some()
                || !edit_window.geometry().is_identity()
                || edit_window.resize().is_some()
                || self.selection.cropped()
        }

        fn asepect_ratio_orientation_changed(&self) {
            let obj = self.obj();
            match self.selection.orientation() {
                LpOrientation::Landscape => {
                    obj.remove_css_class("button-icons-portrait");
                }
                LpOrientation::Portrait => {
                    obj.add_css_class("button-icons-portrait");
                }
            }
        }

        fn show_resize_dialog(&self) {
            let obj = self.obj();
            // The size shown includes a pending crop
            self.apply_crop();

            let edit_window = obj.edit_window();
            let (width, height) = self.image.image_size();
            let dialog = LpResizeDialog::new(
                (width.max(1) as u32, height.max(1) as u32),
                edit_window.resize().unwrap_or(1.),
            );
            dialog.connect_scale_chosen(glib::clone!(
                #[weak]
                edit_window,
                move |_, scale| edit_window.set_resize(Some(scale))
            ));
            dialog.present(Some(&*obj));
        }

        fn set_mode(&self, mode: String) {
            if *self.mode.borrow() == mode {
                return;
            }

            let obj = self.obj();

            // Leaving the crop view commits the selection, like rotating does
            if self.mode.borrow().as_str() == "crop" {
                self.apply_crop();
            }
            // Leaving markup adds the text being typed
            if self.mode.borrow().as_str() == "markup" {
                self.markup_canvas.finish_text();
            }

            let is_crop = mode == "crop";
            // The crop selection needs the whole picture
            if is_crop && !self.image.is_best_fit() {
                let center = (
                    self.image.width() as f64 / 2.,
                    self.image.height() as f64 / 2.,
                );
                self.image.zoom_at(self.image.best_fit_zoom(), center);
            }
            // A crop at the picture's edge can still be zoomed to the middle
            self.image.set_overscroll(is_crop);
            self.size_label.set_visible(is_crop);
            if !is_crop {
                self.aspect_button.set_active(false);
                self.geometry_button.set_active(false);
            }
            self.selection.set_visible(is_crop);
            self.selection.set_can_target(is_crop);
            let is_markup = mode == "markup";
            self.markup_side.set_visible(is_markup);
            self.markup_canvas.set_can_target(is_markup);
            self.markup_canvas.set_focusable(is_markup);
            self.markup_canvas.clear_selection();
            self.markup_canvas.cancel_color_pick();
            for action in [
                "edit-crop.apply-crop",
                "edit-crop.mirror-horizontally",
                "edit-crop.mirror-vertically",
                "edit-crop.rotate-cw",
                "edit-crop.rotate-ccw",
                "edit-crop.resize",
            ] {
                obj.action_set_enabled(action, is_crop);
            }
            // The mode is first set while the widget is constructed
            let reset_enabled = obj.try_edit_window().is_some() && self.is_reset_enabled();
            self.set_reset_enabled(is_crop && reset_enabled);

            if self.mode_stack.child_by_name(&mode).is_some() {
                self.mode_stack.set_visible_child_name(&mode);
            }

            if mode == "adjust" {
                self.adjust.sync();
            }
            if is_markup && obj.try_edit_window().is_some() {
                // The picture can have another size after cropping
                self.sync_markup_metrics();
            }

            if let Some(edit_window) = obj.try_edit_window() {
                edit_window.end_coalescing();
            }

            self.mode.replace(mode);
            obj.notify_mode();
        }
    }
}

glib::wrapper! {
    pub struct LpEditCrop(ObjectSubclass<imp::LpEditCrop>)
    @extends gtk::Widget, adw::Bin,
    @implements gtk::Buildable, gtk::Accessible, gtk::ConstraintTarget;
}

impl LpEditCrop {
    /// Smallest size that shows all buttons of the pills plus some picture
    pub fn min_size(&self) -> (i32, i32) {
        let imp = self.imp();
        let width = imp.pills_size(gtk::Orientation::Horizontal, -1) + 24;
        // Undo pill above, margin below and room for the picture
        let height = imp.pills_size(gtk::Orientation::Vertical, width) + 12 + 40 + 120;
        (width, height)
    }

    /// Height of the tools at the bottom of the current tab
    pub fn pills_height(&self) -> i32 {
        let width = self.width();
        self.imp().pills_size(gtk::Orientation::Vertical, width)
    }

    pub fn new(original_image: LpImage) -> Self {
        let obj: Self = glib::Object::builder()
            .property("original_image", original_image)
            .build();

        obj
    }

    pub fn selection(&self) -> LpEditCropSelection {
        self.imp().selection.clone()
    }

    fn handle_error(&self, res: Result<(), EditingError>) {
        if let Err(err) = res {
            self.window_show_error(
                &gettext("Failed to Edit Image"),
                &format!("Failed to edit image: {err}"),
                ErrorType::General,
            );
        }
    }

    pub fn apply_crop(&self) {
        self.imp().apply_crop();
    }

    /// Zooms so the crop selection fills the view
    pub fn zoom_to_crop(&self) {
        self.imp().zoom_to_crop();
    }

    /// Closes the open pill (aspect ratios, markup options or colours) or
    /// colour picking, if there is one. Returns whether one was closed.
    pub fn close_transient(&self) -> bool {
        self.imp().close_transient()
    }

    /// Stops zooming to the crop, for example when the selection is dragged
    pub fn stop_crop_zoom(&self) {
        self.imp().stop_crop_zoom();
    }

    pub fn image(&self) -> LpImage {
        self.imp().image.clone()
    }

    /// Zooms in or out a step, or back to best fit, outside Crop
    pub fn zoom_step(&self, direction: i32) {
        let imp = self.imp();
        imp.stop_crop_zoom();
        match direction {
            0 => imp.image.zoom_best_fit(),
            d if d > 0 => imp.image.zoom_in_center(),
            _ => imp.image.zoom_out_center(),
        }
    }

    /// The markup tools' bar
    pub fn markup_tools(&self) -> crate::widgets::edit::LpEditMarkup {
        self.imp().markup.get()
    }

    pub fn markup_canvas(&self) -> LpMarkupCanvas {
        self.imp().markup_canvas.clone()
    }

    pub fn markup_changed(&self) {
        self.imp().markup_canvas.queue_draw();
    }

    /// Shows the size of the crop selection, and the size after resizing
    pub fn update_size_label(&self) {
        let imp = self.imp();
        let Some(edit_window) = self.try_edit_window() else {
            return;
        };

        let (width, height) = imp
            .selection
            .crop_area_image_coord()
            .map(|(_, _, w, h)| (w, h))
            .unwrap_or_else(|| {
                let (w, h) = imp.image.image_size();
                (w.max(0) as u32, h.max(0) as u32)
            });

        let mut label = format!("{width} × {height}");
        if let Some(scale) = edit_window.resize() {
            let (width, height) = crate::editing::render::scaled_size((width, height), scale);
            label.push_str(&format!("  →  {width} × {height}"));
        }
        imp.size_label.set_label(&label);

        imp.set_reset_enabled(self.mode() == "crop" && imp.is_reset_enabled());
    }

    /// Updates the geometry controls after the geometry, or the rotations
    /// and flips it is seen through, changed
    pub fn geometry_changed(&self) {
        let imp = self.imp();
        imp.sync_geometry();
        imp.set_reset_enabled(self.mode() == "crop" && imp.is_reset_enabled());
    }

    /// Updates controls after undo or redo
    pub fn state_restored(&self) {
        let imp = self.imp();
        imp.adjust.sync();
        imp.sync_geometry();
        imp.markup_canvas.queue_draw();
        imp.set_reset_enabled(self.mode() == "crop" && imp.is_reset_enabled());
    }
}
