//! Poll OpenShell at startup and every 30 seconds thereafter. See
//! [`super::table`] for the sandbox-owned resource cleanup rules.

use std::sync::Arc;
use std::time::Duration;

use super::table::SandboxTable;
use crate::daemon::log;
use crate::exec::find_exe;
use crate::openshell::list_sandboxes;
use crate::vm::manager::Manager;

/// Complete the initial pass before the daemon serves requests. All later
/// observations and removals run in order on one background thread.
pub(crate) fn start_polling(sandboxes: Arc<SandboxTable>, mgr: Arc<Manager>) {
    let mut last_error = None;
    let mut poll = move || {
        let result = sandboxes.reconcile(
            || list_sandboxes(&find_exe("openshell")?),
            |sandbox| mgr.sandbox_removed(sandbox),
        );
        let error = match result {
            Ok(observed) => {
                mgr.stop_nonready(&observed);
                None
            }
            Err(e) => Some(format!("{e:#}")),
        };
        if let Some(e) = &error
            && error != last_error
        {
            log!("Can't check the state of sandboxes: {e}");
        }
        last_error = error;
    };
    poll();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_secs(30));
            poll();
        }
    });
}
