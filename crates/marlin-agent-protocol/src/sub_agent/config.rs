// SPDX-FileCopyrightText: 2026 tao3k team and Contributors
//
// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later

//! Typed TOML sub-agent spawn configuration loading, validation, and profile sets.

use std::{
    collections::BTreeSet,
    error::Error,
    fmt::{self, Display, Formatter},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::{HookAgentScope, RuntimeEnvironmentActivationPolicy};

use super::types::{
    SubAgentConfigSurface, SubAgentContextPolicy, SubAgentSpawnPolicy, SubAgentSpawnProfile,
    SubAgentSpawnProfileId, SubAgentSpawnStrategy, SubAgentType,
};

/// Maximum `TOML` sub-agent spawn configuration file size accepted from disk (256 KiB).
pub const MAX_SUB_AGENT_CONFIG_BYTES: usize = 256 * 1024;

const MAX_SUB_AGENT_DEPTH: u32 = 16;
const MAX_SUB_AGENT_ID_BYTES: usize = 128;
const MAX_SCHEME_IDENTIFIER_BYTES: usize = 256;

/// Compiled typed configuration for a single named sub-agent spawn profile.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SubAgentSpawnConfig {
    pub profile_id: SubAgentSpawnProfileId,
    pub agent_type: SubAgentType,
    pub role: String,
    pub nickname: Option<String>,
    pub hook_agent_scope: HookAgentScope,
    pub environment_activation: Option<RuntimeEnvironmentActivationPolicy>,
    pub surface: SubAgentConfigSurface,
    pub strategy: SubAgentSpawnStrategy,
    pub policy: SubAgentSpawnPolicy,
}

/// Compiled typed sub-agent spawn profiles loaded from a TOML profile document.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
pub struct SubAgentSpawnConfigSet {
    profiles: Vec<SubAgentSpawnConfig>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct SubAgentSpawnConfigTomlDocument {
    profiles: Vec<SubAgentSpawnProfileToml>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct SubAgentSpawnProfileToml {
    profile_id: SubAgentSpawnProfileId,
    agent_type: SubAgentType,
    role: String,
    nickname: Option<String>,
    hook_agent_scope: Option<HookAgentScope>,
    environment_activation: Option<RuntimeEnvironmentActivationPolicy>,
    strategy: Option<SubAgentSpawnStrategy>,
    policy: Option<SubAgentSpawnPolicy>,
}

/// Error raised while loading or validating sub-agent spawn profile configuration.
#[derive(Debug)]
pub enum SubAgentSpawnConfigError {
    Io {
        path: PathBuf,
        source: io::Error,
    },
    ConfigTooLarge {
        path: PathBuf,
        limit: usize,
    },
    Toml(toml::de::Error),
    EmptyProfileField {
        profile_id: Option<SubAgentSpawnProfileId>,
        field: &'static str,
    },
    DuplicateProfileId {
        profile_id: SubAgentSpawnProfileId,
    },
    InvalidPolicy {
        profile_id: SubAgentSpawnProfileId,
        reason: String,
    },
}


impl SubAgentSpawnConfig {
    pub fn toml(
        profile_id: impl Into<SubAgentSpawnProfileId>,
        agent_type: impl Into<SubAgentType>,
        role: impl Into<String>,
    ) -> Self {
        let profile_id = profile_id.into();
        Self {
            policy: SubAgentSpawnPolicy::read_only(SubAgentContextPolicy::workspace_read(
                profile_id.as_str().to_owned(),
            )),
            profile_id,
            agent_type: agent_type.into(),
            role: role.into(),
            nickname: None,
            hook_agent_scope: HookAgentScope::SubAgent,
            environment_activation: None,
            surface: SubAgentConfigSurface::Toml,
            strategy: SubAgentSpawnStrategy::Declarative,
        }
    }

    pub fn with_hook_agent_scope(mut self, hook_agent_scope: HookAgentScope) -> Self {
        self.hook_agent_scope = hook_agent_scope;
        self
    }

    pub fn with_nickname(mut self, nickname: impl Into<String>) -> Self {
        self.nickname = Some(nickname.into());
        self
    }

    pub fn with_environment_activation(
        mut self,
        activation: RuntimeEnvironmentActivationPolicy,
    ) -> Self {
        self.environment_activation = Some(activation);
        self
    }

    pub fn with_strategy(mut self, strategy: SubAgentSpawnStrategy) -> Self {
        self.strategy = strategy;
        self
    }

    pub fn with_policy(mut self, policy: SubAgentSpawnPolicy) -> Self {
        self.policy = policy;
        self
    }

    pub fn child_session_id(&self) -> &str {
        self.policy
            .context
            .session_id
            .as_deref()
            .unwrap_or(self.profile_id.as_str())
    }
}

impl SubAgentSpawnConfigSet {
    pub fn new(profiles: Vec<SubAgentSpawnConfig>) -> Result<Self, SubAgentSpawnConfigError> {
        validate_unique_profiles(&profiles)?;
        Ok(Self { profiles })
    }

    pub fn from_toml_str(source: &str) -> Result<Self, SubAgentSpawnConfigError> {
        let document: SubAgentSpawnConfigTomlDocument =
            toml::from_str(source).map_err(SubAgentSpawnConfigError::Toml)?;
        document.compile()
    }

    pub fn from_toml_path(path: impl AsRef<Path>) -> Result<Self, SubAgentSpawnConfigError> {
        let path = path.as_ref();
        let file = File::open(path).map_err(|source| SubAgentSpawnConfigError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let mut source = String::new();
        file.take((MAX_SUB_AGENT_CONFIG_BYTES + 1) as u64)
            .read_to_string(&mut source)
            .map_err(|source| SubAgentSpawnConfigError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        if source.len() > MAX_SUB_AGENT_CONFIG_BYTES {
            return Err(SubAgentSpawnConfigError::ConfigTooLarge {
                path: path.to_path_buf(),
                limit: MAX_SUB_AGENT_CONFIG_BYTES,
            });
        }
        Self::from_toml_str(&source)
    }

    pub fn profiles(&self) -> &[SubAgentSpawnConfig] {
        &self.profiles
    }

    pub fn into_profiles(self) -> Vec<SubAgentSpawnConfig> {
        self.profiles
    }

    pub fn profile(&self, profile_id: &SubAgentSpawnProfileId) -> Option<&SubAgentSpawnConfig> {
        self.profiles
            .iter()
            .find(|profile| &profile.profile_id == profile_id)
    }
}

impl SubAgentSpawnConfigTomlDocument {
    fn compile(self) -> Result<SubAgentSpawnConfigSet, SubAgentSpawnConfigError> {
        let profiles = self
            .profiles
            .into_iter()
            .map(SubAgentSpawnProfileToml::compile)
            .collect::<Result<Vec<_>, _>>()?;
        SubAgentSpawnConfigSet::new(profiles)
    }
}

impl SubAgentSpawnProfileToml {
    fn compile(self) -> Result<SubAgentSpawnConfig, SubAgentSpawnConfigError> {
        validate_text_field("profile_id", self.profile_id.as_str(), None)?;
        validate_text_field(
            "agent_type",
            self.agent_type.as_str(),
            Some(&self.profile_id),
        )?;
        validate_text_field("role", &self.role, Some(&self.profile_id))?;

        let mut config = SubAgentSpawnConfig::toml(self.profile_id, self.agent_type, self.role);
        if let Some(nickname) = self.nickname {
            validate_text_field("nickname", &nickname, Some(&config.profile_id))?;
            config = config.with_nickname(nickname);
        }
        if let Some(hook_agent_scope) = self.hook_agent_scope {
            config = config.with_hook_agent_scope(hook_agent_scope);
        }
        if let Some(environment_activation) = self.environment_activation {
            config = config.with_environment_activation(environment_activation);
        }
        if let Some(strategy) = self.strategy {
            config = config.with_strategy(strategy);
        }
        if let Some(policy) = self.policy {
            config = config.with_policy(policy);
        }
        Ok(config)
    }
}


impl Display for SubAgentSpawnConfigError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(
                    formatter,
                    "failed to read sub-agent spawn config `{}`: {source}",
                    path.display()
                )
            }
            Self::ConfigTooLarge { path, limit } => {
                write!(
                    formatter,
                    "sub-agent spawn config `{}` exceeds maximum allowed size of {limit} bytes",
                    path.display()
                )
            }
            Self::Toml(error) => write!(
                formatter,
                "failed to parse sub-agent spawn profile TOML: {error}"
            ),
            Self::EmptyProfileField { profile_id, field } => {
                if let Some(profile_id) = profile_id {
                    write!(
                        formatter,
                        "sub-agent spawn profile `{profile_id}` has empty `{field}`"
                    )
                } else {
                    write!(formatter, "sub-agent spawn profile has empty `{field}`")
                }
            }
            Self::DuplicateProfileId { profile_id } => {
                write!(
                    formatter,
                    "duplicate sub-agent spawn profile `{profile_id}`"
                )
            }
            Self::InvalidPolicy { profile_id, reason } => {
                write!(
                    formatter,
                    "invalid sub-agent spawn profile `{profile_id}` policy: {reason}"
                )
            }
        }
    }
}

impl Error for SubAgentSpawnConfigError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Toml(error) => Some(error),
            Self::ConfigTooLarge { .. }
            | Self::EmptyProfileField { .. }
            | Self::DuplicateProfileId { .. }
            | Self::InvalidPolicy { .. } => None,
        }
    }
}

fn validate_unique_profiles(
    profiles: &[SubAgentSpawnConfig],
) -> Result<(), SubAgentSpawnConfigError> {
    let mut seen = BTreeSet::new();
    for profile in profiles {
        validate_text_field("profile_id", profile.profile_id.as_str(), None)?;
        validate_text_field(
            "agent_type",
            profile.agent_type.as_str(),
            Some(&profile.profile_id),
        )?;
        validate_text_field("role", &profile.role, Some(&profile.profile_id))?;
        validate_sub_agent_policy(profile)?;
        if !seen.insert(profile.profile_id.clone()) {
            return Err(SubAgentSpawnConfigError::DuplicateProfileId {
                profile_id: profile.profile_id.clone(),
            });
        }
    }
    Ok(())
}

fn validate_sub_agent_policy(
    profile: &SubAgentSpawnConfig,
) -> Result<(), SubAgentSpawnConfigError> {
    let id = profile.profile_id.as_str();
    if id != id.trim()
        || id.len() > MAX_SUB_AGENT_ID_BYTES
        || id.contains("..")
        || id
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '/' | '\\'))
    {
        return Err(SubAgentSpawnConfigError::InvalidPolicy {
            profile_id: profile.profile_id.clone(),
            reason: "profile_id must be <= 128 bytes without whitespace, control chars, or path traversal".to_owned(),
        });
    }

    let perms = &profile.policy.permissions;
    if perms.read_only && perms.workspace_write {
        return Err(SubAgentSpawnConfigError::InvalidPolicy {
            profile_id: profile.profile_id.clone(),
            reason: "contradictory permissions: `read_only = true` cannot combine with `workspace_write = true`".to_owned(),
        });
    }

    let perf = &profile.policy.performance;
    if perf.max_concurrency == Some(0) {
        return Err(SubAgentSpawnConfigError::InvalidPolicy {
            profile_id: profile.profile_id.clone(),
            reason: "`max_concurrency` must be >= 1 when specified".to_owned(),
        });
    }
    if perf.timeout_ms == Some(0) {
        return Err(SubAgentSpawnConfigError::InvalidPolicy {
            profile_id: profile.profile_id.clone(),
            reason: "`timeout_ms` must be >= 1 when specified".to_owned(),
        });
    }
    if perf.token_budget == Some(0) {
        return Err(SubAgentSpawnConfigError::InvalidPolicy {
            profile_id: profile.profile_id.clone(),
            reason: "`token_budget` must be >= 1 when specified".to_owned(),
        });
    }
    if perf
        .max_depth
        .is_some_and(|depth| depth > MAX_SUB_AGENT_DEPTH)
    {
        return Err(SubAgentSpawnConfigError::InvalidPolicy {
            profile_id: profile.profile_id.clone(),
            reason: format!("`max_depth` exceeds maximum bound {MAX_SUB_AGENT_DEPTH}"),
        });
    }
    if perms.descendant_spawn && !matches!(perf.max_depth, Some(1..=MAX_SUB_AGENT_DEPTH)) {
        return Err(SubAgentSpawnConfigError::InvalidPolicy {
            profile_id: profile.profile_id.clone(),
            reason: format!(
                "`descendant_spawn = true` requires explicit `max_depth` in 1..={MAX_SUB_AGENT_DEPTH}"
            ),
        });
    }

    if let SubAgentSpawnStrategy::Scheme {
        module, procedure, ..
    } = &profile.strategy
    {
        if module.is_empty()
            || module != module.trim()
            || module.len() > MAX_SCHEME_IDENTIFIER_BYTES
            || module.starts_with('/')
            || module.contains("..")
            || module
                .chars()
                .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '\\')
        {
            return Err(SubAgentSpawnConfigError::InvalidPolicy {
                profile_id: profile.profile_id.clone(),
                reason: format!("invalid Scheme strategy module `{module}`"),
            });
        }
        if let Some(proc_name) = procedure
            && (proc_name.is_empty()
                || proc_name != proc_name.trim()
                || proc_name.len() > MAX_SCHEME_IDENTIFIER_BYTES
                || proc_name.contains("..")
                || proc_name
                    .chars()
                    .any(|ch| ch.is_control() || ch.is_whitespace() || matches!(ch, '/' | '\\')))
        {
            return Err(SubAgentSpawnConfigError::InvalidPolicy {
                profile_id: profile.profile_id.clone(),
                reason: format!("invalid Scheme strategy procedure `{proc_name}`"),
            });
        }
    }

    Ok(())
}

fn validate_text_field(
    field: &'static str,
    value: &str,
    profile_id: Option<&SubAgentSpawnProfileId>,
) -> Result<(), SubAgentSpawnConfigError> {
    if value.trim().is_empty() {
        return Err(SubAgentSpawnConfigError::EmptyProfileField {
            profile_id: profile_id.cloned(),
            field,
        });
    }
    Ok(())
}

impl SubAgentSpawnProfile {
    pub fn from_config(config: &SubAgentSpawnConfig) -> Self {
        Self {
            profile_id: config.profile_id.clone(),
            agent_type: config.agent_type.clone(),
            role: config.role.clone(),
            nickname: config.nickname.clone(),
            hook_agent_scope: config.hook_agent_scope.clone(),
        }
    }
}
