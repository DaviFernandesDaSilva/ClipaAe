//! ClipaAe has no signed update channel yet, so update checks report
//! "up to date" instead of contacting the upstream Encore releases.
//! When ClipaAe publishes its own releases, restore the real updater here
//! with ClipaAe's own signing key.
use tauri::{ipc::Channel, AppHandle, State};

#[derive(Default)]
pub struct UpdateState;

#[derive(serde::Serialize)]
pub struct AvailableUpdate {
    version: String,
    notes: Option<String>,
}

#[derive(Clone, serde::Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum UpdateProgress {
    Downloading {
        downloaded: usize,
        total: Option<u64>,
    },
    Preparing,
    Installing,
}

#[tauri::command]
pub async fn check_for_updates(
    app: AppHandle,
    state: State<'_, UpdateState>,
) -> Result<Option<AvailableUpdate>, String> {
    let _ = (app, state);
    Ok(None)
}

#[tauri::command]
pub async fn install_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
    on_progress: Channel<UpdateProgress>,
) -> Result<(), String> {
    let _ = (app, state, on_progress);
    Err("ClipaAe does not have an update channel yet.".into())
}

pub fn resume_after_update(app: &AppHandle) {
    let _ = app;
}
