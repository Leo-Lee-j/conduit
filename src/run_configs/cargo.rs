use super::*;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
pub(crate) enum CargoTarget {
    Bin(String),
    Example(String),
}

impl CargoTarget {
    pub fn name(&self) -> &str {
        match self {
            Self::Bin(name) | Self::Example(name) => name,
        }
    }

    fn flag(&self) -> &'static str {
        match self {
            Self::Bin(_) => "--bin",
            Self::Example(_) => "--example",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct CargoConfig {
    /// Relative to the Conduit workspace, independent of the application's cwd.
    pub manifest: String,
    pub target: CargoTarget,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub features: Vec<String>,
    #[serde(default)]
    pub no_default_features: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
}

impl CargoConfig {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(word(&self.manifest), invalid());
        let manifest = relative(&self.manifest)?;
        ensure!(
            manifest.file_name() == Some(OsStr::new("Cargo.toml")),
            invalid()
        );
        let name = |value: &str| {
            word(value)
                && value.len() <= 256
                && !value.starts_with('-')
                && !value
                    .chars()
                    .any(|c| c.is_whitespace() || c == '/' || c == ':' || c == char::from(92))
        };
        ensure!(name(self.target.name()), invalid());
        ensure!(self.package.as_deref().is_none_or(name), invalid());
        ensure!(self.profile.as_deref().is_none_or(name), invalid());
        ensure!(
            self.features.len() <= 128
                && self.features.iter().all(|feature| {
                    word(feature)
                        && !feature.starts_with('-')
                        && !feature.chars().any(|c| c.is_whitespace() || c == ',')
                })
                && self.args.len() <= 128
                && self
                    .args
                    .iter()
                    .all(|arg| arg.len() <= 4096 && !arg.contains('\0')),
            invalid()
        );
        Ok(())
    }

    pub(super) fn check_manifest(&self, root: &Path) -> Result<()> {
        let manifest = root.join(relative(&self.manifest)?).canonicalize()?;
        ensure!(
            manifest.starts_with(root) && manifest.is_file(),
            conduit::i18n::text("run_configs.outside_workspace")
        );
        Ok(())
    }

    pub(super) fn invocation(&self, root: &Path) -> Result<Vec<String>> {
        self.validate()?;
        let manifest = crate::child::normalized_dir(&root.join(relative(&self.manifest)?));
        let mut args = vec![
            "run".into(),
            "--manifest-path".into(),
            manifest.to_string_lossy().into_owned(),
        ];
        if let Some(package) = &self.package {
            args.extend(["--package".into(), package.clone()]);
        }
        args.extend([self.target.flag().into(), self.target.name().into()]);
        if !self.features.is_empty() {
            args.extend(["--features".into(), self.features.join(",")]);
        }
        if self.no_default_features {
            args.push("--no-default-features".into());
        }
        if let Some(profile) = &self.profile {
            args.extend(["--profile".into(), profile.clone()]);
        }
        if !self.args.is_empty() {
            args.push("--".into());
            args.extend(self.args.iter().cloned());
        }
        Ok(args)
    }
}

#[cfg(test)]
mod tests;
