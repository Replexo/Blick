// Copyright (c) 2023-2026 Sophie Herold
// Copyright (c) 2023 Automeris naranja
// Copyright (c) 2023 Christopher Davis
// Copyright (c) 2024 Andre Klapper
// Copyright (c) 2024 Dexter Reed
// Copyright (c) 2025 sid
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

use gettextrs::gettext;

use crate::config;

pub async fn dialog() -> adw::AboutDialog {
    // Builders are a pattern that allow you to create
    // an object and set all relevant properties very
    // easily in a way that's idiomatic to Rust.
    let dialog = adw::AboutDialog::builder()
        .application_name("Blick")
        .application_icon(config::APP_ID)
        .version(config::VERSION)
        .developer_name("Replexo")
        .website("https://github.com/Replexo/Blick")
        .issue_url("https://github.com/Replexo/Blick/issues")
        .comments("An image viewer with editing, based on Loupe")
        .developers(["Replexo"])
        // Translators: Replace "translator-credits" with your names, one name per line
        .translator_credits(gettext("translator-credits"))
        .copyright("Copyright © 2026 Replexo\nCopyright © 2020–2026 the Loupe authors")
        .license_type(gtk::License::Gpl30)
        .debug_info(debug_info().await)
        .build();
    dialog.add_credit_section(
        Some("Icons"),
        &[
            "MingCute Icons https://www.mingcute.com/",
            "coolicons by Kryston Schwarze https://github.com/krystonschwarze/coolicons",
            "Framework7 Icons https://framework7.io/icons/",
        ],
    );
    dialog.add_legal_section(
        "Framework7 Icons",
        Some("Copyright © Vladimir Kharlampidi"),
        gtk::License::MitX11,
        None,
    );
    dialog.add_legal_section("MingCute Icons", None, gtk::License::Apache20, None);
    dialog.add_legal_section(
        "coolicons",
        Some("Copyright © 2026 Kryston Schwarze"),
        gtk::License::MitX11,
        None,
    );
    dialog.add_credit_section(
        Some("Timeline Scrubber"),
        &["Verso by Jakob Hviid https://github.com/jakobhviid/verso"],
    );
    dialog.add_legal_section("Verso", Some("Copyright © 2026 Jakob Hviid"), gtk::License::MitX11, None);
    dialog.add_credit_section(Some("Place Names"), &["GeoNames https://www.geonames.org/"]);
    dialog.add_legal_section(
        "GeoNames",
        Some("Place names from GeoNames, licensed under CC BY 4.0"),
        gtk::License::Custom,
        Some("<a href=\"https://creativecommons.org/licenses/by/4.0/\">Creative Commons Attribution 4.0</a>"),
    );
    dialog.add_credit_section(
        Some("Based on Loupe by"),
        &[
            "Christopher Davis",
            "Sophie Herold",
            "The GNOME Project https://www.gnome.org",
        ],
    );
    dialog.add_legal_section(
        "Loupe",
        Some("Copyright © 2020–2026 Christopher Davis, Sophie Herold et al."),
        gtk::License::Gpl30,
        None,
    );
    dialog
}

fn is_sandboxed() -> bool {
    #[cfg(target_os = "linux")]
    return ashpd::is_sandboxed();
    #[cfg(not(target_os = "linux"))]
    false
}

fn etc() -> std::path::PathBuf {
    if is_sandboxed() {
        std::path::PathBuf::from("/run/host/etc")
    } else {
        std::path::PathBuf::from("/etc")
    }
}

fn os_release() -> String {
    let os_release = etc().join("os-release");
    std::fs::read_to_string(os_release).unwrap_or_default()
}

async fn debug_info() -> String {
    [
        format!("- Version: {}", config::VERSION),
        format!("- App ID: {}", config::APP_ID),
        format!(
            "- Sandboxed: {} {}",
            is_sandboxed(),
            std::env::var("container").unwrap_or_default()
        ),
        format!("\n##### OS Information\n```\n{}\n```", os_release()),
    ]
    .join("\n")
}
