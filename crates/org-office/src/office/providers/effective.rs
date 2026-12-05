//! The execution a member runs with (`TASK-333.16`, `TASK-333.17`): its own configuration or,
//! when it has none, the organization's single ready model profile on this office. Read-only and
//! shared by routing, readiness and metrics so every view agrees.

use org_proto::providers::{ConnectionReadinessStatus, DiscoveredModelEntitlement};
use org_proto::{ApiError, ErrorCode};

use crate::office::{Office, OfficeError};
use crate::organization::records::{
    ModelProfile, PermissionPreset, ProviderConnection, ReasoningEffort,
};
use crate::providers::OfficeConnectionModel;

pub struct EffectiveExecution {
    pub profile: ModelProfile,
    pub model_id: String,
    pub preset: PermissionPreset,
    pub effort: Option<ReasoningEffort>,
    pub revision: u64,
}

fn storage(what: &str) -> ApiError {
    ApiError::new(ErrorCode::StorageError, format!("could not load {what}"))
}

impl Office {
    /// The member's configured execution, or the implicit route when it has none; `None` when
    /// it has none and no single ready profile can stand in.
    pub fn effective_execution(
        &self,
        employee_id: &str,
    ) -> Result<Option<EffectiveExecution>, ApiError> {
        let exec = self
            .load_agent_execution(employee_id)
            .map_err(|_| storage("execution config"))?;
        let Some(cfg) = exec else {
            return self.implicit_execution();
        };
        if !cfg.enabled {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "EXECUTION_DISABLED: agent execution configuration is disabled",
            ));
        }
        let Some(profile) = self
            .load_model_profile(cfg.model_profile_id.as_str())
            .map_err(|_| storage("model profile"))?
        else {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "PROFILE_NOT_FOUND: assigned model profile does not exist",
            ));
        };
        if profile.archived {
            return Err(ApiError::new(
                ErrorCode::Conflict,
                "PROFILE_ARCHIVED: assigned model profile is archived",
            ));
        }
        Ok(Some(EffectiveExecution {
            profile,
            model_id: cfg.model_id,
            preset: cfg.permission_preset,
            effort: cfg.effort,
            revision: cfg.meta.revision,
        }))
    }

    /// The one unarchived profile with a ready connection here, on that connection's first
    /// confirmed model in the order the operator reported them (`provider refresh --model`);
    /// `None` when zero or several profiles qualify.
    pub fn implicit_execution(&self) -> Result<Option<EffectiveExecution>, ApiError> {
        let now_ms = self.current_time_ms();
        let profiles = self
            .load_model_profiles()
            .map_err(|_| storage("model profiles"))?;
        let mut found = None;
        for profile in profiles.into_iter().filter(|p| !p.archived) {
            let Some(model_id) = self.first_ready_model(&profile, now_ms)? else {
                continue;
            };
            let exec = EffectiveExecution {
                profile,
                model_id,
                preset: PermissionPreset::SafeAsk,
                effort: None,
                revision: 0,
            };
            if found.replace(exec).is_some() {
                return Ok(None);
            }
        }
        Ok(found)
    }

    fn first_ready_model(
        &self,
        profile: &ModelProfile,
        now_ms: u64,
    ) -> Result<Option<String>, ApiError> {
        for cid in pool_connection_ids(profile) {
            let conn = self
                .load_provider_connection(cid)
                .map_err(|_| storage("provider connection"))?;
            let Some(conn) = conn.filter(|c| c.enabled && !c.archived) else {
                continue;
            };
            if self.connection_ready(&conn, now_ms)?.is_err() {
                continue;
            }
            let models = self
                .load_connection_models(cid)
                .map_err(|_| storage("connection models"))?;
            if let Some(m) = models.into_iter().find(|m| {
                m.entitlement == DiscoveredModelEntitlement::Confirmed && !m.is_stale(now_ms)
            }) {
                return Ok(Some(m.model_id));
            }
        }
        Ok(None)
    }

    /// The binding revision of a connection that is bound and freshly observed ready here, or
    /// the reason it is not.
    pub fn connection_ready(
        &self,
        conn: &ProviderConnection,
        now_ms: u64,
    ) -> Result<Result<u64, &'static str>, ApiError> {
        let cid = conn.id.as_str();
        let Some(binding) = self
            .load_connection_binding(cid)
            .map_err(|_| storage("binding"))?
        else {
            return Ok(Err("NOT_BOUND"));
        };
        let Some(state) = self
            .load_connection_state(cid)
            .map_err(|_| storage("connection state"))?
        else {
            return Ok(Err("STATE_UNKNOWN"));
        };
        if state.status != ConnectionReadinessStatus::Ready
            || state.is_stale(binding.revision, now_ms)
        {
            return Ok(Err(match state.status {
                ConnectionReadinessStatus::AuthExpired => "AUTH_EXPIRED",
                ConnectionReadinessStatus::Unavailable => "UNAVAILABLE",
                _ => "STATE_STALE",
            }));
        }
        Ok(Ok(binding.revision))
    }

    /// Runtime driver of the profile's primary (first) connection, if loadable.
    pub fn primary_pool_driver(
        &self,
        profile: &ModelProfile,
    ) -> Result<Option<String>, OfficeError> {
        let Some(first_cid) = pool_connection_ids(profile).into_iter().next() else {
            return Ok(None);
        };
        Ok(self
            .load_provider_connection(first_cid)?
            .map(|c| c.runtime_driver))
    }

    /// Selects a confirmed, non-stale model on `conn` matching `target_model`, or — when
    /// `allow_cross_harness_fallback` is true and `conn.runtime_driver` differs from the pool's
    /// `primary_driver` — that fallback connection's first confirmed, non-stale model (`TASK-433.2`,
    /// `doc-88` §6). Fails closed (`Ok(None)`) when no verified model qualifies.
    pub fn resolve_candidate_model(
        &self,
        conn: &ProviderConnection,
        primary_driver: Option<&str>,
        target_model: &str,
        allow_cross_harness_fallback: bool,
        now_ms: u64,
    ) -> Result<Option<OfficeConnectionModel>, OfficeError> {
        let models = self.load_connection_models(conn.id.as_str())?;
        let mut first_confirmed: Option<OfficeConnectionModel> = None;
        for model in models {
            if model.entitlement != DiscoveredModelEntitlement::Confirmed || model.is_stale(now_ms)
            {
                continue;
            }
            if model.model_id == target_model {
                return Ok(Some(model));
            }
            if first_confirmed.is_none() {
                first_confirmed = Some(model);
            }
        }
        if allow_cross_harness_fallback
            && primary_driver.is_some_and(|driver| driver != conn.runtime_driver)
        {
            return Ok(first_confirmed);
        }
        Ok(None)
    }
}

/// A profile's connection pool in priority order; a generated profile with no explicit pool
/// runs on the connection it was generated for.
pub fn pool_connection_ids(profile: &ModelProfile) -> Vec<&str> {
    if profile.connection_ids.is_empty() {
        profile
            .generated_for_connection_id
            .iter()
            .map(|id| id.as_str())
            .collect()
    } else {
        profile
            .connection_ids
            .iter()
            .map(|id| id.as_str())
            .collect()
    }
}
