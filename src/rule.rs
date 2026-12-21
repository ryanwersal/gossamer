use anyhow::{Result, ensure};

/// Metadata shared by configuration, rule inspection and reporting.
#[derive(Clone, Copy, Debug)]
pub struct Rule {
    pub id: &'static str,
    pub severity: &'static str,
    pub description: &'static str,
    pub plugin: Option<&'static str>,
    pub recommended: bool,
    pub settings: &'static [Setting],
}

impl Rule {
    pub const fn new(id: &'static str, severity: &'static str, description: &'static str) -> Self {
        Self {
            id,
            severity,
            description,
            plugin: None,
            recommended: true,
            settings: &[],
        }
    }

    pub const fn plugin(mut self, name: &'static str) -> Self {
        self.plugin = Some(name);
        self
    }

    /// Exclude this rule from the recommended preset.
    pub const fn optional(mut self) -> Self {
        self.recommended = false;
        self
    }

    pub const fn settings(mut self, settings: &'static [Setting]) -> Self {
        self.settings = settings;
        self
    }

    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            !self.id.trim().is_empty()
                && self.id != "preset"
                && !self.description.trim().is_empty()
                && matches!(self.severity, "info" | "warn" | "error")
                && self.plugin.is_none_or(|name| !name.trim().is_empty()),
            "invalid rule definition for {:?}",
            self.id
        );
        for (i, setting) in self.settings.iter().enumerate() {
            let key = setting.name();
            if let Setting::TokenMap(_, values) = setting {
                ensure!(!values.is_empty(), "no choices for {key} on {}", self.id);
            }
            ensure!(
                !key.trim().is_empty()
                    && key != "severity"
                    && !self.settings[..i].iter().any(|s| s.name() == key),
                "invalid or duplicate setting {key:?} for {}",
                self.id
            );
        }
        Ok(())
    }
}

/// Rule-specific TOML fields. Severity is available for every rule.
#[derive(Clone, Copy, Debug)]
pub enum Setting {
    Integer(&'static str),
    Boolean(&'static str),
    Strings(&'static str),
    /// ASCII case-insensitive tokens mapped to a closed set of values.
    TokenMap(&'static str, &'static [&'static str]),
}

impl Setting {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Integer(key)
            | Self::Boolean(key)
            | Self::Strings(key)
            | Self::TokenMap(key, _) => key,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Integer(_) => "nonnegative integer",
            Self::Boolean(_) => "boolean",
            Self::Strings(_) => "string array",
            Self::TokenMap(..) => "case-insensitive token table",
        }
    }

    pub(crate) fn normalize(&self, table: &mut toml::Table) -> Result<()> {
        if let Self::TokenMap(key, _) = self
            && let Some(tokens) = table.get_mut(*key).and_then(toml::Value::as_table_mut)
        {
            for (token, value) in std::mem::take(tokens) {
                ensure!(
                    !token.trim().is_empty()
                        && tokens.insert(token.to_ascii_lowercase(), value).is_none(),
                    "empty or duplicate token {token:?} in {key}"
                );
            }
        }
        Ok(())
    }

    pub(crate) fn accepts(&self, value: &toml::Value) -> bool {
        match self {
            Self::Integer(_) => value.as_integer().is_some_and(|n| n >= 0),
            Self::Boolean(_) => value.is_bool(),
            Self::Strings(_) => value
                .as_array()
                .is_some_and(|a| a.iter().all(toml::Value::is_str)),
            Self::TokenMap(_, choices) => value.as_table().is_some_and(|t| {
                t.values()
                    .all(|v| v.as_str().is_some_and(|s| choices.contains(&s)))
            }),
        }
    }
}
