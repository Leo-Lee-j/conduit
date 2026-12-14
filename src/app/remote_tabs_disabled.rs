//! Builds without the `remote` feature never open remote-session tabs.
use super::*;

impl ConduitApp {
    pub(in crate::app) fn activate_remote_document(
        &mut self,
        _: Option<u64>,
        _: &mut Context<Self>,
    ) {
    }

    pub(in crate::app) fn remote_document_view(&self, _: u64) -> Option<AnyElement> {
        None
    }

    pub(in crate::app) fn remote_document_label(&self, _: u64, _: &App) -> (String, String) {
        (String::new(), String::new())
    }

    pub(in crate::app) fn close_remote_document(&mut self, _: u64, _: &mut Context<Self>) {}

    pub(in crate::app) fn open_remote_hosts(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    pub(in crate::app) fn remote_mirror(&self, _: u64) -> Option<&SessionRecord> {
        None
    }

    pub(in crate::app) fn remote_mirror_mut(&mut self, _: u64) -> Option<&mut SessionRecord> {
        None
    }

    pub(in crate::app) fn remote_sidebar_rows(&self) -> Vec<sidebar::RemoteWorkspaceRows> {
        Vec::new()
    }
}
