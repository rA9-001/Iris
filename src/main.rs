#![windows_subsystem = "windows"]

mod associations;
mod bundle;
mod clip;
mod engine;
mod folder;
mod frame;
mod gfx;
mod icons;
mod instance;
mod loc;
mod media;
mod registry;
mod settings;
mod text;
mod trace;
mod ui;

fn main() {
    mark!("process running");
    let argument = std::env::args_os().nth(1).unwrap_or_default();
    match argument.to_str().unwrap_or_default().to_ascii_lowercase().as_str() {
        // Sets Iris up with Windows without opening a window, so it can be run again after
        // moving the exe. The exit code is the number of file types that open in Iris.
        "--set-default" if settings::profile().is_some() => return,
        "--set-default" => {
            // The names this writes into the registry are read by people.
            loc::set_language(settings::Settings::load().language);
            let claimed = associations::register().map_or(0, |_| associations::claim_available());
            std::process::exit(claimed as i32);
        }
        // The other half: takes every key back out. A portable program has no uninstaller.
        "--remove" => {
            if settings::profile().is_none() {
                associations::unregister();
            }
            return bundle::remove();
        }
        // Part of the build: see `engine::load`.
        "--build-cache" => std::process::exit(!engine::build_cache() as i32),
        _ => {}
    }

    // Canonical, because a running Iris has a different idea of the current folder.
    let path = Some(argument).filter(|a| !a.is_empty()).and_then(|a| std::path::absolute(a).ok());
    if !instance::claim(path.as_deref()) {
        return mark!("handed to the running window");
    }
    // Before anything else: building the engine takes about as long as getting a window
    // up, so side by side one of the two is free.
    let engine = engine::Engine::start();
    let path = path.filter(|p| p.is_file());
    if path.is_some() {
        engine::warm_up_graphics();
    }
    ui::player::run(engine, path);
}
