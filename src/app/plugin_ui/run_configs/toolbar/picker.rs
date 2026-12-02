use super::*;
use crate::run_configs::Template;

// Owned by the open popover so each opening starts a fresh search.
pub(super) struct PickerSearch {
    pub input: Entity<InputState>,
    _changes: Subscription,
}

impl PickerSearch {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder(label("run_configs.search")));
        input.read(cx).focus_handle(cx).focus(window, cx);
        let changes = cx.subscribe(&input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            input,
            _changes: changes,
        }
    }
}

pub(super) struct RunType {
    pub name: &'static str,
    mark: Option<&'static str>,
}

pub(super) fn run_type(template: &Template) -> RunType {
    let (name, mark) = match template {
        Template::Cargo(_) => ("Rust / Cargo", "rust"),
        Template::Maven { goals, .. } if goals.iter().any(|goal| goal == "spring-boot:run") => {
            ("Spring Boot", "spring")
        }
        Template::Gradle { task, .. } if task.rsplit(':').next() == Some("bootRun") => {
            ("Spring Boot", "spring")
        }
        Template::Maven { .. } => ("Maven", "maven"),
        Template::Gradle { .. } => ("Gradle", "gradle"),
        Template::JavaJar { .. } => ("Java JAR", "java"),
        Template::NodeScript { manager, .. } => (manager.program(), manager.program()),
        Template::Python { .. } => ("Python", "python"),
        Template::Command { .. } => {
            return RunType {
                name: label("run_configs.command"),
                mark: None,
            };
        }
    };
    RunType {
        name,
        mark: Some(mark),
    }
}

impl RunType {
    pub(super) fn icon(&self) -> AnyElement {
        match self.mark {
            Some(mark) => brand_image(mark).into_any_element(),
            None => Icon::new(FullIconName::SquareTerminal)
                .size(px(14.))
                .flex_shrink_0()
                .text_color(rgb(palette().muted))
                .into_any_element(),
        }
    }

    pub(super) fn matches(&self, name: &str, query: &str) -> bool {
        query.is_empty()
            || name.to_lowercase().contains(query)
            || self.name.to_lowercase().contains(query)
            || (self.name.contains(' ')
                && self.name.replace(' ', "").to_lowercase().contains(query))
    }
}

pub(super) fn list_width(
    configs: &[&RunConfig],
    status: impl Fn(&RunConfig) -> String,
    window: &Window,
) -> Pixels {
    let style = window.text_style();
    let measure = |text: &str, font_size| {
        let run = style.to_run(text.len());
        window
            .text_system()
            .shape_line(
                text.to_owned().into(),
                ui_text_size(font_size).to_pixels(window.rem_size()),
                &[run],
                None,
            )
            .width
    };
    // Two size_6 actions, the type and selection marks, row padding and gaps.
    let chrome = window.rem_size() * 3. + px(64.);
    let limit = (window.viewport_size().width - px(28.)).max(px(1.));
    let mut width = px(220.).min(limit);
    for config in configs {
        if width >= limit {
            break;
        }
        width = width
            .max(chrome + measure(&config.name, 12.) + measure(&status(config), 11.).min(px(92.)))
            .min(limit);
    }
    width
}
