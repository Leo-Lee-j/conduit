use super::{CargoConfig, CargoTarget, Editor, Template, new_config};
use gpui_kit::AppContext;

// Editing a discovered configuration must preserve its build options rather than
// silently turning features or application arguments into Cargo flags.
#[gpui_kit::test]
fn cargo_editor_roundtrips_binary_and_example_options(cx: &mut gpui_kit::TestAppContext) {
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "cargo-editor");
    for target in [
        CargoTarget::Bin("server".into()),
        CargoTarget::Example("demo".into()),
    ] {
        cx.update(|window, cx| {
            let mut config = new_config(root.clone());
            config.name = "Rust application".into();
            config.cwd = "crates/api".into();
            config.template = Template::Cargo(CargoConfig {
                manifest: "crates/api/Cargo.toml".into(),
                target,
                package: Some("api".into()),
                features: vec!["tls".into(), "logging".into()],
                no_default_features: true,
                profile: Some("release".into()),
                args: vec!["--port".into(), "8080".into(), "two words".into()],
            });
            let expected = serde_json::to_value(&config).unwrap();
            let editor =
                cx.new(|cx| Editor::new(app.downgrade(), config, vec![], None, window, cx));
            let draft = editor.read(cx).draft(cx).unwrap();
            draft.validate().unwrap();
            assert_eq!(serde_json::to_value(&draft).unwrap(), expected);
            editor.update(cx, |editor, cx| {
                editor
                    .cargo_features
                    .update(cx, |input, cx| input.set_value("foo, bar baz", window, cx));
                editor
                    .cargo_profile
                    .update(cx, |input, cx| input.set_value("", window, cx));
                editor.cargo_no_defaults = false;
            });
            let draft = editor.read(cx).draft(cx).unwrap();
            let Template::Cargo(cargo) = draft.template else {
                panic!("Cargo type lost");
            };
            assert_eq!(cargo.features, ["foo", "bar", "baz"]);
            assert!(cargo.profile.is_none());
            assert!(!cargo.no_default_features);
            assert_eq!(cargo.args, ["--port", "8080", "two words"]);
        });
    }
}
