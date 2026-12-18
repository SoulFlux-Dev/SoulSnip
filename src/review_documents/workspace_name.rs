//! Workspace display-name normalization and persistence helpers.

use super::*;

impl ReviewWorkspace {
    pub fn normalize_image_name(raw: &str) -> Result<String, SmartPngError> {
        let mut name = crate::config::sanitize_filename_component(raw);
        loop {
            if !name
                .get(name.len().saturating_sub(4)..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".png"))
            {
                break;
            }
            name.truncate(name.len() - 4);
            name = crate::config::sanitize_filename_component(&name);
        }
        if name.is_empty() || name.len() > 120 {
            return Err(error("Use an image name between 1 and 120 bytes."));
        }
        Ok(name)
    }

    pub fn image_name(&self) -> Option<String> {
        self.display_name.as_ref().map(|name| format!("{name}.png"))
    }

    pub fn sync_renamed_from(&mut self, updated: &Self) {
        if self.id != updated.id {
            return;
        }
        self.root = updated.root.clone();
        self.display_name = updated.display_name.clone();
        self.generation = updated.generation;
        self.disk_catalog = updated.disk_catalog.clone();
        self.previous_catalog = updated.previous_catalog.clone();
    }

    pub fn rename(&mut self, raw: &str) -> Result<(), SmartPngError> {
        let name = Self::normalize_image_name(raw)?;
        let root = self.root()?.to_path_buf();
        let desired = format!("{name}.soulsnip");
        if self.display_name.as_ref() == Some(&name)
            && root.file_name() == Some(std::ffi::OsStr::new(&desired))
        {
            return Ok(());
        }
        let _lock = WorkspaceLock::acquire(self)?;
        self.assert_current()?;
        let renamed_root = deletion::rename_workspace_directory(&root, &self.id, &name)?;
        let mut staged = self.clone();
        staged.display_name = Some(name);
        staged.root = Some(renamed_root.clone());
        if let Err(err) = staged.commit() {
            if renamed_root != root
                && let Some(old_name) = root.file_name()
            {
                let _ =
                    deletion::rename_workspace_directory_exact(&renamed_root, &self.id, old_name);
            }
            return Err(err);
        }
        *self = staged;
        Ok(())
    }
}
