use super::*;
use crate::run_configs::{PYTHON_READY, PyTarget, VENV_PYTHON};

pub(super) struct Python;
impl Detector for Python {
    fn detect(&self, view: &mut WorkspaceView, project: &Path, found: &mut Project<'_>) {
        let interpreter = view
            .file(&project.join(VENV_PYTHON))
            .then(|| format!("./{VENV_PYTHON}"));
        let mut add = |name, target, args, guessed, reason| {
            found.add(
                name,
                Template::Python {
                    interpreter: interpreter.clone(),
                    target,
                    args,
                },
                guessed,
                reason,
                Some(PYTHON_READY),
                Vec::new(),
            )
        };
        if let Some(toml) = view
            .text(&project.join("pyproject.toml"))
            .and_then(|text| text.parse::<toml::Value>().ok())
            && let Some(scripts) = toml
                .get("project")
                .and_then(|project| project.get("scripts"))
                .and_then(toml::Value::as_table)
        {
            for (name, entry) in scripts
                .iter()
                .filter_map(|(name, entry)| Some((name, entry.as_str()?)))
                .take(MAX_CANDIDATES + 1)
            {
                add(
                    format!("Python · {name}"),
                    PyTarget::EntryPoint(entry.into()),
                    Vec::new(),
                    false,
                    format!("pyproject.toml · project.scripts.{name}"),
                );
            }
        }
        if view.file(&project.join("manage.py")) {
            add(
                "Django · runserver".into(),
                PyTarget::Script("manage.py".into()),
                vec!["runserver".into()],
                false,
                "manage.py".into(),
            );
        }
        let lock = ["uv.lock", "poetry.lock"]
            .into_iter()
            .find(|file| view.file(&project.join(file)));
        for path in ["main.py", "app.py"] {
            if view.file(&project.join(path)) {
                let reason = lock.map_or_else(|| path.into(), |lock| format!("{path} · {lock}"));
                add(
                    format!("Python · {path}"),
                    PyTarget::Script(path.into()),
                    Vec::new(),
                    true,
                    reason,
                );
            }
        }
    }
}
