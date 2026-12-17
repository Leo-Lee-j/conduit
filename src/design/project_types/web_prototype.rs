use super::ProjectTypeHandler;

pub(super) struct Handler;

impl ProjectTypeHandler for Handler {
    fn design_prompt(&self, task: &crate::workflow::WorkItem) -> String {
        format!(
            "{}\n\n{}\n\n{}",
            conduit::i18n::text("design.design_prompt"),
            task.prompt(),
            conduit::i18n::text("design.output_prompt")
        )
    }

    fn preferred_entry(&self) -> &'static str {
        "index.html"
    }

    fn handoff_instructions(&self) -> String {
        "Read the snapshot files, including binary assets and linked styles/scripts.".into()
    }
}
