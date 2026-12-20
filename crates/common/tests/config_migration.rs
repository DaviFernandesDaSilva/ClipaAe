// Migration safety: an unparseable config must survive the first
// save of the in-memory defaults (the UI saves defaults back on
// startup, e.g. the what's-new "mark seen" write).
use encore_common::{config_load_problem, Config};
use std::path::PathBuf;

fn setup(contents: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("clipaae-config-migration-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("ClipaAe");
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_var("XDG_CONFIG_HOME", &base);
    // Windows reads APPDATA instead (see platform::config_dir).
    std::env::set_var("APPDATA", &base);
    let path = dir.join("config.json");
    std::fs::write(&path, contents).unwrap();
    path
}

#[test]
fn unreadable_config_is_backed_up_before_defaults_are_saved() {
    let path = setup("{config quebrada");
    let cfg = Config::load();
    assert!(config_load_problem().is_some());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{config quebrada");

    // The UI routinely saves the loaded (default) config back.
    cfg.save().unwrap();

    let backup = path.with_file_name("config.json.bak-ilegivel");
    assert_eq!(
        std::fs::read_to_string(&backup).unwrap(),
        "{config quebrada",
        "the unreadable original must survive as a backup"
    );
    // And the live config is now valid, loadable JSON.
    let reloaded = Config::load();
    assert!(config_load_problem().is_none());
    assert_eq!(reloaded.hotkey, cfg.hotkey);
}
