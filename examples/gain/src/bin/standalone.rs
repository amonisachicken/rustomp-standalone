// SPDX-License-Identifier: GPL-3.0-or-later

//! Standalone binary for the gain example. This is the entire plugin-side
//! integration: `AppInfo` + `run`.

fn main() {
    rustomp_standalone::run::<gain_example::GainPlugin>(
        rustomp_standalone::AppInfo::from_plugin::<gain_example::GainPlugin>(
            "com.honeypieeffects.gain_example.standalone",
        )
        .with_sidebar_width(340),
    );
}
