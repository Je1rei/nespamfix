#![cfg_attr(not(test), windows_subsystem = "windows")]
mod assets;
mod classic;
#[cfg(not(test))]
mod atlas;
#[cfg_attr(test, allow(dead_code))]
mod backup_panel;
mod connections;
mod desktop;
mod diagnostics;
mod dns;
#[cfg(test)]
#[allow(dead_code)]
mod editor;
mod engine;
#[cfg_attr(test, allow(dead_code))]
mod games;
mod geo;
mod server_label;
mod hosts;
#[cfg_attr(test, allow(dead_code))]
mod ipsets;
#[cfg_attr(test, allow(dead_code))]
mod journal;
mod live;
mod mods;
mod processes;
mod profile;
mod routing;
#[cfg_attr(test, allow(dead_code))]
mod scenario;
mod selection;
#[cfg_attr(test, allow(dead_code))]
mod servers;
#[cfg_attr(test, allow(dead_code))]
mod share;
mod sounds;
mod store;
mod support_report;
mod tg;
#[cfg_attr(test, allow(dead_code))]
mod tg_compare;
#[cfg_attr(test, allow(dead_code))]
mod tg_meter;
#[cfg_attr(test, allow(dead_code))]
mod tg_profile;
mod traffic;
mod trail;
#[cfg(not(test))]
mod tray;
mod tray_layout;
mod tunnel;
#[cfg(not(test))]
mod ui;
mod ui_text;
mod ui_ids;
mod glass_backdrop;
mod glass_motion;
mod glass_interaction;
mod glass_switch;
mod closing;
#[cfg_attr(test, allow(dead_code))]
mod update_panel;
#[cfg_attr(test, allow(dead_code))]
mod updates;
mod versions;
mod vpn;
mod vpn_probe;
mod zapret;
#[cfg(not(test))]
fn main() {
    ui::run();
}
