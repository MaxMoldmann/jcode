//! Per-session shell overlay carried by client requests.
//!
//! Values may be credentials, so `Debug` redacts both the environment map and
//! the ordered path list. Persistent storage must never include this type.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Shell environment and ordered PATH entries owned by one session.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionShell {
    /// Environment variables overlaid on the daemon's environment for session commands.
    #[serde(default)]
    pub env: HashMap<String, String>,
    /// Directories prepended to `PATH` in order, ahead of any session `PATH`.
    #[serde(default)]
    pub path: Vec<String>,
}

impl SessionShell {
    pub fn is_empty(&self) -> bool {
        self.env.is_empty() && self.path.is_empty()
    }
}

impl std::fmt::Debug for SessionShell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionShell")
            .field("env", &"[REDACTED]")
            .field("path", &"[REDACTED]")
            .finish()
    }
}
