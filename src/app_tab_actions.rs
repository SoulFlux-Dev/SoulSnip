//! Tab naming, confirmed deletion, and modal input policy.
use super::*;

impl WorkspaceTabManager {
    pub(super) fn render_pending_deletion_retry(&mut self, ui: &mut Ui) -> Option<Rect> {
        let pending = self.pending_deletions.first()?;
        let response = ui.button("Retry folder deletion").on_hover_text(&pending.last_error);
        if response.clicked() {
            self.retry_pending_deletions();
        }
        Some(response.rect)
    }

    pub(super) fn discover_pending_deletions(&mut self, directory: &std::path::Path) {
        if self.deletion_scan_directory.as_deref() == Some(directory) {
            return;
        }
        self.deletion_scan_directory = Some(directory.to_path_buf());
        for pending in crate::review_documents::PendingWorkspaceDeletion::discover(directory) {
            if !self.pending_deletions.iter().any(|item| item.ticket == pending.ticket) {
                self.pending_deletions.push(pending);
            }
        }
    }

    pub fn retry_pending_deletions(&mut self) {
        self.pending_deletions.retain_mut(|pending| match pending.retry() {
            Ok(()) => false,
            Err(error) => {
                pending.last_error = error.to_string();
                true
            }
        });
        self.tab_action_error =
            self.pending_deletions.first().map(|pending| pending.last_error.clone());
    }
    pub fn tab_action_open(&self) -> bool {
        self.rename_tab.is_some()
            || self.delete_tab.is_some()
            || self.unsaved_close_tab.is_some()
            || self.unsaved_quit_prompt
    }

    /// Deletes the tab's managed .soulsnip folder and closes all tabs sharing it.
    pub fn delete_tab_workspace(
        &mut self,
        id: DocumentTabId,
        chrome: &mut CsdWindowChrome,
        config: &mut SoulSnipConfig,
    ) -> Result<(), crate::smart_png::SmartPngError> {
        use crate::smart_png::SmartPngError;
        let session = self
            .sessions
            .iter()
            .find(|session| session.id == id)
            .ok_or_else(|| SmartPngError::IoError("The tab is no longer open.".into()))?;
        let workspace = session.canvas.review_workspace.as_ref().ok_or_else(|| {
            SmartPngError::IoError("Save this image before deleting its managed folder.".into())
        })?;
        let root = workspace.directory().map(std::path::Path::to_path_buf);
        let owns_root = |session: &DocumentSession| {
            session
                .canvas
                .review_workspace
                .as_ref()
                .is_some_and(|workspace| workspace.directory() == root.as_deref())
        };
        if self.sessions.iter().filter(|session| owns_root(session)).any(|session| {
            matches!(session.voice_memo.status_recording, RecordingStatus::Recording { .. })
                || session.canvas.drag_mode.is_some()
        }) {
            return Err(SmartPngError::IoError(
                "Finish recording and canvas interactions before deleting this folder.".into(),
            ));
        }
        if let Some(pending) = workspace.delete_directory()? {
            self.pending_deletions.push(pending);
        }
        let active_id = self.active_tab_id();
        self.sessions.retain_mut(|session| {
            if owns_root(session) {
                session.voice_memo.stop_all_streams();
                false
            } else {
                true
            }
        });
        let retained_active = self.sessions.iter().position(|session| session.id == active_id);
        self.active_tab_index = retained_active.unwrap_or(0);
        self.ensure_non_empty();
        self.rename_tab = None;
        self.rename_focus_pending = false;
        self.delete_tab = None;
        self.tab_action_error = None;
        if retained_active.is_none() {
            self.activate_current_tab(chrome, config);
        } else {
            self.sync_active_tab_metadata(chrome);
        }
        Ok(())
    }

    pub fn rename_tab(
        &mut self,
        id: DocumentTabId,
        raw: &str,
        chrome: &mut CsdWindowChrome,
    ) -> Result<(), crate::smart_png::SmartPngError> {
        use crate::smart_png::SmartPngError;
        let index = self
            .sessions
            .iter()
            .position(|session| session.id == id)
            .ok_or_else(|| SmartPngError::IoError("The tab is no longer open.".into()))?;
        let old_root = self.sessions[index]
            .canvas
            .review_workspace
            .as_ref()
            .and_then(|workspace| workspace.directory().map(std::path::Path::to_path_buf));
        let shares_target = |session: &DocumentSession| {
            session.id == id
                || old_root.as_deref().is_some_and(|root| {
                    session
                        .canvas
                        .review_workspace
                        .as_ref()
                        .is_some_and(|workspace| workspace.directory() == Some(root))
                })
        };
        if self.sessions.iter().filter(|session| shares_target(session)).any(|session| {
            matches!(session.voice_memo.status_recording, RecordingStatus::Recording { .. })
                || session.canvas.drag_mode.is_some()
        }) {
            return Err(SmartPngError::IoError(
                "Finish recording and canvas interactions before renaming this tab.".into(),
            ));
        }
        self.sessions[index].rename(raw)?;
        if let Some(old_root) = old_root
            && let Some(updated) = self.sessions[index].canvas.review_workspace.clone()
            && let Some(new_root) = updated.directory().map(std::path::Path::to_path_buf)
        {
            for sibling in &mut self.sessions {
                if sibling.id != id
                    && sibling.canvas.review_workspace.as_ref().is_some_and(|workspace| {
                        workspace.id == updated.id
                            && workspace.directory() == Some(old_root.as_path())
                    })
                {
                    sibling.canvas.review_workspace.as_mut().unwrap().sync_renamed_from(&updated);
                    if new_root != old_root {
                        sibling.rebase_managed_paths(&old_root, &new_root);
                    }
                    sibling.restore_image_name();
                }
            }
        }
        self.sync_active_tab_metadata(chrome);
        Ok(())
    }
}

impl SoulSnipApp {
    pub(super) fn render_tab_context_menu(&mut self, ui: &mut Ui, index: usize, id: DocumentTabId) {
        let folder = self.tabs.sessions[index].saved_folder().map(std::path::Path::to_path_buf);
        let has_workspace = self.tabs.sessions[index].canvas.review_workspace.is_some();
        if ui
            .add_enabled(folder.is_some(), egui::Button::new("Open Folder"))
            .on_disabled_hover_text("Save the image to open its folder.")
            .clicked()
            && let Some(folder) = folder
        {
            let result = std::path::absolute(&folder)
                .map_err(|error| error.to_string())
                .and_then(|path| crate::settings::open_folder(&path));
            if let Err(error) = result {
                self.set_persistent_notice(format!("Could not open image folder: {error}"));
            }
            ui.close();
        }
        if ui.button("Rename tab...").clicked() {
            self.tabs.open_rename_tab(id);
            ui.close();
        }
        if ui.add_enabled(has_workspace, egui::Button::new("Delete image folder...")).clicked() {
            self.tabs.delete_tab = Some(id);
            self.tabs.tab_action_error = None;
            ui.close();
        }
    }

    pub(super) fn request_tab_close(&mut self, index: usize) {
        let Some(session) = self.tabs.sessions.get(index) else {
            return;
        };
        if session.is_populated() && !session.has_saved_path() {
            self.tabs.unsaved_close_tab = Some(session.id);
            self.tabs.tab_action_error = None;
            let canvas = &mut self.tabs.active_session_mut().canvas;
            canvas.cancel_active_drag();
            canvas.close_context_menu();
        } else {
            self.tabs.close_tab_at(index, &mut self.chrome, &mut self.config);
        }
    }

    fn render_unsaved_close_modal(&mut self, ctx: &egui::Context, id: DocumentTabId) {
        enum Decision {
            Save,
            Delete,
        }

        let Some(index) = self.tabs.sessions.iter().position(|session| session.id == id) else {
            self.tabs.unsaved_close_tab = None;
            self.tabs.tab_action_error = None;
            return;
        };
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::new("soulsnip_close_unsaved_tab")).show(ctx, |ui| {
            ui.heading("Save this image?");
            ui.label(self.tabs.sessions[index].title());
            ui.label("Delete closes the tab and discards this unsaved image.");
            if let Some(error) = &self.tabs.tab_action_error {
                ui.label(error);
            }
            ui.horizontal(|ui| {
                let save = ui.button("Save").clicked();
                let delete = ui.button("Delete").clicked();
                cancel = ui.button("Cancel").clicked();
                if save {
                    Some(Decision::Save)
                } else if delete {
                    Some(Decision::Delete)
                } else {
                    None
                }
            })
            .inner
        });
        if cancel || modal.should_close() {
            self.tabs.unsaved_close_tab = None;
            self.tabs.tab_action_error = None;
            return;
        }
        match modal.inner {
            None => return,
            Some(Decision::Delete) => {}
            Some(Decision::Save) => {
                let mut config = self.config.clone();
                config.apply_router_bounds(&self.path_router);
                let session = &mut self.tabs.sessions[index];
                if let Some(workspace) = &session.canvas.review_workspace {
                    workspace.restore_export_settings(&mut config);
                }
                match session.save_review_to_disk(&config, &mut self.clipboard) {
                    Ok(path) => {
                        self.set_transient_notice(format!("Document saved: {}", path.display()));
                    }
                    Err(error) => {
                        self.tabs.tab_action_error = Some(format!("Save failed: {error}"));
                        return;
                    }
                }
            }
        }
        self.tabs.close_confirmed_tab(index, &mut self.chrome, &mut self.config);
        self.tabs.unsaved_close_tab = None;
        self.tabs.tab_action_error = None;
    }

    fn render_unsaved_quit_modal(&mut self, ctx: &egui::Context) {
        enum Decision {
            SaveAll,
            DiscardAll,
        }

        let unsaved = self.tabs.unsaved_tab_indices();
        if unsaved.is_empty() {
            self.tabs.unsaved_quit_prompt = false;
            self.tabs.tab_action_error = None;
            self.confirm_quit_application(ctx, false);
            return;
        }
        let mut cancel = false;
        let heading = if unsaved.len() == 1 {
            "Save unsaved image before quitting?".to_owned()
        } else {
            format!("Save {} unsaved images before quitting?", unsaved.len())
        };
        let modal = egui::Modal::new(egui::Id::new("soulsnip_quit_unsaved_tabs")).show(ctx, |ui| {
            ui.heading(heading);
            for &idx in unsaved.iter().take(5) {
                ui.label(self.tabs.sessions[idx].title());
            }
            if unsaved.len() > 5 {
                ui.label(format!("... and {} more", unsaved.len() - 5));
            }
            ui.label("Discard all closes Soul Snip and discards unsaved changes.");
            if let Some(error) = &self.tabs.tab_action_error {
                ui.label(error);
            }
            ui.horizontal(|ui| {
                let save_all = ui.button("Save all").clicked();
                let discard_all = ui.button("Discard all").clicked();
                cancel = ui.button("Cancel").clicked();
                if save_all {
                    Some(Decision::SaveAll)
                } else if discard_all {
                    Some(Decision::DiscardAll)
                } else {
                    None
                }
            })
            .inner
        });
        if cancel || modal.should_close() {
            self.tabs.unsaved_quit_prompt = false;
            self.tabs.tab_action_error = None;
            self.last_close_window_decision = Some(CloseWindowDecision::Cancelled);
            return;
        }
        match modal.inner {
            None => return,
            Some(Decision::DiscardAll) => {}
            Some(Decision::SaveAll) => {
                for idx in unsaved {
                    let mut config = self.config.clone();
                    config.apply_router_bounds(&self.path_router);
                    let session = &mut self.tabs.sessions[idx];
                    if let Some(workspace) = &session.canvas.review_workspace {
                        workspace.restore_export_settings(&mut config);
                    }
                    let title = session.title().to_owned();
                    if let Err(error) = session.save_review_to_disk(&config, &mut self.clipboard) {
                        self.tabs.tab_action_error =
                            Some(format!("Save failed ({title}): {error}"));
                        return;
                    }
                }
            }
        }
        self.tabs.unsaved_quit_prompt = false;
        self.tabs.tab_action_error = None;
        self.confirm_quit_application(ctx, false);
    }

    pub(super) fn render_tab_action_modal(&mut self, ctx: &egui::Context) {
        if self.tabs.unsaved_quit_prompt {
            self.render_unsaved_quit_modal(ctx);
        } else if let Some(id) = self.tabs.unsaved_close_tab {
            self.render_unsaved_close_modal(ctx, id);
        } else if let Some((id, mut name)) = self.tabs.rename_tab.clone() {
            let mut apply = false;
            let mut cancel = false;
            let mut enter_submitted = false;
            let modal = egui::Modal::new(egui::Id::new("soulsnip_rename_tab")).show(ctx, |ui| {
                ui.heading("Rename tab");
                ui.label("Image name (also renames the saved folder or file)");
                let edit_id = egui::Id::new("soulsnip_rename_tab_input");
                let edit_resp = ui.add(egui::TextEdit::singleline(&mut name).id(edit_id));
                if self.tabs.rename_focus_pending {
                    self.tabs.rename_focus_pending = false;
                    let mut state = egui::TextEdit::load_state(ctx, edit_id).unwrap_or_default();
                    state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(name.chars().count()),
                    )));
                    egui::TextEdit::store_state(ctx, edit_id, state);
                    edit_resp.request_focus();
                }
                enter_submitted =
                    edit_resp.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter));
                if let Some(error) = &self.tabs.tab_action_error {
                    ui.label(error);
                }
                ui.horizontal(|ui| {
                    apply = ui.button("Rename").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
            apply |= enter_submitted;
            self.tabs.rename_tab = Some((id, name.clone()));
            if cancel || modal.should_close() {
                self.tabs.rename_tab = None;
                self.tabs.rename_focus_pending = false;
                self.tabs.tab_action_error = None;
            } else if apply {
                match self.tabs.rename_tab(id, &name, &mut self.chrome) {
                    Ok(()) => {
                        self.tabs.rename_tab = None;
                        self.tabs.rename_focus_pending = false;
                        self.tabs.tab_action_error = None;
                    }
                    Err(error) => self.tabs.tab_action_error = Some(error.to_string()),
                }
            }
        } else if let Some(id) = self.tabs.delete_tab {
            let mut confirm = false;
            let mut cancel = false;
            let modal = egui::Modal::new(egui::Id::new("soulsnip_delete_tab")).show(ctx, |ui| {
                ui.heading("Delete image folder?");
                if let Some(session) = self.tabs.sessions.iter().find(|session| session.id == id) {
                    ui.label(session.title());
                    if let Some(root) = session.canvas.review_workspace.as_ref().and_then(|workspace| workspace.directory()) {
                        ui.label(root.display().to_string());
                    }
                }
                ui.label("Permanently delete this .soulsnip folder, all review context and unsaved edits, and close its tabs. This cannot be undone.");
                if let Some(error) = &self.tabs.tab_action_error { ui.label(error); }
                ui.horizontal(|ui| {
                    confirm = ui.button("Delete folder").clicked();
                    cancel = ui.button("Cancel").clicked();
                });
            });
            if cancel || modal.should_close() {
                self.tabs.delete_tab = None;
                self.tabs.tab_action_error = None;
            } else if confirm
                && let Err(error) =
                    self.tabs.delete_tab_workspace(id, &mut self.chrome, &mut self.config)
            {
                self.tabs.tab_action_error = Some(error.to_string());
            }
        }
    }
}

impl DocumentSession {
    pub(super) fn saved_folder(&self) -> Option<&std::path::Path> {
        use std::path::Path;

        self.canvas
            .review_workspace
            .as_ref()
            .filter(|workspace| workspace.has_saved_image())
            .and_then(|workspace| workspace.directory())
            .or_else(|| {
                let parent = self.canvas.last_saved_path.as_deref()?.parent()?;
                Some(if parent.as_os_str().is_empty() { Path::new(".") } else { parent })
            })
    }

    pub(super) fn save_review_to_disk(
        &mut self,
        config: &SoulSnipConfig,
        clipboard: &mut ClipboardPipeline,
    ) -> Result<std::path::PathBuf, crate::smart_png::SmartPngError> {
        if matches!(self.voice_memo.status_recording, RecordingStatus::Recording { .. }) {
            return Err(crate::smart_png::SmartPngError::IoError(
                "Finish recording before saving a review document.".into(),
            ));
        }
        ExportCoordinator::save_review_document(
            &mut self.canvas,
            &mut self.review_margin,
            config,
            clipboard,
        )?;
        let workspace = self.canvas.review_workspace.as_ref().unwrap();
        let (path, bytes) = workspace.active_smart_png()?;
        self.canvas.document_name = workspace
            .image_name()
            .unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned());
        self.canvas.last_saved_path = Some(path.clone());
        self.canvas.last_saved_smart_png = Some(bytes);
        self.canvas.history.mark_saved();
        self.canvas.is_dirty = false;
        Ok(path)
    }

    pub(super) fn restore_image_name(&mut self) {
        if let Some(workspace) = &self.canvas.review_workspace
            && let Some(name) = &workspace.display_name
        {
            self.review_margin.export_base_name = name.clone();
            self.canvas.document_name = workspace.image_name().unwrap();
        }
    }

    fn rebase_managed_paths(&mut self, old_root: &std::path::Path, new_root: &std::path::Path) {
        if let Some(path) = &mut self.canvas.last_saved_path {
            rebase_path_prefix(path, old_root, new_root);
        }
        if let Some(
            crate::manifest::ManifestExportOutcome::Generated { written_path: Some(path), .. }
            | crate::manifest::ManifestExportOutcome::BypassedEmptyNotes {
                skipped_path: Some(path),
                ..
            },
        ) = &mut self.review_margin.last_exported_manifest
        {
            rebase_path_prefix(path, old_root, new_root);
        }
        if let Some(receipt) = &mut self.review_margin.last_quick_copy_receipt {
            rebase_path_prefix(&mut receipt.saved_png_path, old_root, new_root);
            if let Some(path) = &mut receipt.saved_md_path {
                rebase_path_prefix(path, old_root, new_root);
            }
        }
    }

    pub fn rename(&mut self, raw: &str) -> Result<(), crate::smart_png::SmartPngError> {
        let name = crate::review_documents::ReviewWorkspace::normalize_image_name(raw)?;
        if let Some(workspace) = &mut self.canvas.review_workspace {
            let old_root = workspace.directory().map(std::path::Path::to_path_buf);
            workspace.rename(&name)?;
            let new_root = workspace.directory().map(std::path::Path::to_path_buf);
            if let (Some(old_root), Some(new_root)) = (old_root, new_root)
                && old_root != new_root
            {
                self.rebase_managed_paths(&old_root, &new_root);
            }
            self.canvas.document_name = format!("{name}.png");
            self.review_margin.export_base_name = name;
            self.has_user_content = true;
            return Ok(());
        }
        if let Some(old_path) = self.canvas.last_saved_path.clone()
            && let Ok(meta) = std::fs::symlink_metadata(&old_path)
        {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err(crate::smart_png::SmartPngError::IoError(
                        "Cannot rename a redirected file.".into(),
                    ));
                }
            }
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(crate::smart_png::SmartPngError::IoError(
                    "Only regular saved image files can be renamed.".into(),
                ));
            }
            let parent = match old_path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent,
                _ => std::path::Path::new("."),
            };
            let new_filename = format!("{name}.png");
            let new_path = parent.join(&new_filename);
            if old_path != new_path {
                let case_only = cfg!(windows)
                    && old_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .is_some_and(|old_name| old_name.eq_ignore_ascii_case(&new_filename));
                if !case_only && std::fs::symlink_metadata(&new_path).is_ok() {
                    return Err(crate::smart_png::SmartPngError::IoError(format!(
                        "A file named {new_filename} already exists in this folder."
                    )));
                }
                std::fs::rename(&old_path, &new_path).map_err(|error| {
                    crate::smart_png::SmartPngError::IoError(format!(
                        "Could not rename file: {error}"
                    ))
                })?;
                self.canvas.last_saved_path = Some(new_path);
            }
            self.canvas.document_name = new_filename;
            self.review_margin.export_base_name = name;
            self.has_user_content = true;
            return Ok(());
        }
        self.canvas.document_name = format!("{name}.png");
        self.review_margin.export_base_name = name;
        self.canvas.is_dirty = true;
        self.has_user_content = true;
        Ok(())
    }
}

fn rebase_path_prefix(
    path: &mut std::path::PathBuf,
    old_root: &std::path::Path,
    new_root: &std::path::Path,
) {
    let stripped_path = crate::config::strip_verbatim_prefix(path);
    let stripped_old = crate::config::strip_verbatim_prefix(old_root);
    if let Ok(rel) = path.strip_prefix(old_root) {
        *path = new_root.join(rel);
    } else if let Ok(rel) = stripped_path.strip_prefix(&stripped_old) {
        *path = crate::config::strip_verbatim_prefix(new_root).join(rel);
    }
}
