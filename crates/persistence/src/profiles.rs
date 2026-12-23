//! Endpoint profiles, including those imported from a client's own configuration.

use super::*;

impl Store {
    pub fn list_endpoint_profiles(&self) -> Result<Vec<EndpointProfile>> {
        let conn = self.connection.lock().expect("sqlite lock");
        let mut stmt = conn.prepare(&format!(
            "SELECT {PROFILE_COLUMNS} FROM endpoint_profiles ORDER BY created_at DESC"
        ))?;
        stmt.query_map([], profile_row)?.collect()
    }

    pub fn get_endpoint_profile(&self, id: Uuid) -> Result<Option<EndpointProfile>> {
        self.connection
            .lock()
            .expect("sqlite lock")
            .query_row(
                &format!("SELECT {PROFILE_COLUMNS} FROM endpoint_profiles WHERE id=?1"),
                [id.to_string()],
                profile_row,
            )
            .optional()
    }

    pub fn create_endpoint_profile(&self, p: &EndpointProfile) -> Result<()> {
        validate_native_profile(p)?;
        let aliases = serde_json::to_string(&p.model_aliases).map_err(conversion_error)?;
        let mut conn = self.connection.lock().expect("sqlite lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("INSERT INTO endpoint_profiles (id,name,provider,endpoint_url,model,permission_mode,secret_ref,created_at,proxy_url,model_aliases,native_source_id,native_config_dir,native_config_env,environment,effort,models,api,key_header,disabled) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",params![p.id.to_string(),p.name,provider_name(&p.provider),p.endpoint_url,p.model,p.permission_mode,p.secret_ref,p.created_at.to_rfc3339(),p.proxy_url,aliases,p.native_config.as_ref().map(|native| &native.source_id),p.native_config.as_ref().map(|native| &native.config_dir),p.native_config.as_ref().and_then(|native| native.config_env.as_deref()),serde_json::to_string(&p.environment).map_err(conversion_error)?,p.effort,serde_json::to_string(&p.models).map_err(conversion_error)?,p.api,key_header(p)?,p.disabled.as_ref().map(serde_json::to_string).transpose().map_err(conversion_error)?])?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_endpoint_profile(&self, p: &EndpointProfile) -> Result<bool> {
        validate_native_profile(p)?;
        let mut conn = self.connection.lock().expect("sqlite lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(existing) = tx
            .query_row(
                &format!("SELECT {PROFILE_COLUMNS} FROM endpoint_profiles WHERE id=?1"),
                [p.id.to_string()],
                profile_row,
            )
            .optional()?
        else {
            return Ok(false);
        };
        // Native configuration belongs to its source client. A profile rename
        // is allowed; neither retargeting nor injecting overrides is allowed.
        // Ordinary profiles must use the import API to create a native reference.
        if existing.native_config != p.native_config
            || (existing.native_config.is_some() && existing.provider != p.provider)
        {
            return Err(rusqlite::Error::InvalidQuery);
        }
        let aliases = serde_json::to_string(&p.model_aliases).map_err(conversion_error)?;
        let updated = tx.execute("UPDATE endpoint_profiles SET name=?1,endpoint_url=?2,model=?3,permission_mode=?4,secret_ref=?5,proxy_url=?6,model_aliases=?7,environment=?9,effort=?10,models=?11,api=?12,key_header=?13 WHERE id=?8",params![p.name,p.endpoint_url,p.model,p.permission_mode,p.secret_ref,p.proxy_url,aliases,p.id.to_string(),serde_json::to_string(&p.environment).map_err(conversion_error)?,p.effort,serde_json::to_string(&p.models).map_err(conversion_error)?,p.api,key_header(p)?])? == 1;
        tx.commit()?;
        Ok(updated)
    }

    /// Register a reference only: no source file is opened, copied or modified.
    /// IMMEDIATE serializes the lookup/insert across SQLite connections as well
    /// as this Store's mutex; the unique index is the final identity constraint.
    pub fn import_native_profile(
        &self,
        name: &str,
        provider: ProviderKind,
        reference: NativeConfigReference,
    ) -> Result<EndpointProfile> {
        let profile = EndpointProfile {
            id: Uuid::new_v4(),
            name: name.into(),
            provider,
            endpoint_url: None,
            model: None,
            permission_mode: "native".into(),
            secret_ref: None,
            proxy_url: None,
            effort: None,
            effort_default: false,
            model_aliases: Default::default(),
            models: Vec::new(),
            api: None,
            key_header: None,
            native_config: Some(reference),
            disabled: None,
            environment: Default::default(),
            created_at: Utc::now(),
        };
        validate_native_profile(&profile)?;
        let reference = profile
            .native_config
            .as_ref()
            .expect("native import reference");
        let mut conn = self.connection.lock().expect("sqlite lock");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = tx.query_row(
            &format!("SELECT {PROFILE_COLUMNS} FROM endpoint_profiles WHERE provider=?1 AND native_source_id=?2 AND native_config_dir=?3 AND native_config_env IS ?4"),
            params![provider_name(&profile.provider),reference.source_id,reference.config_dir,reference.config_env],
            profile_row,
        ).optional()? {
            return Ok(existing);
        }
        tx.execute(
            "INSERT INTO endpoint_profiles (id,name,provider,permission_mode,created_at,model_aliases,native_source_id,native_config_dir,native_config_env) VALUES (?1,?2,?3,'native',?4,'{}',?5,?6,?7)",
            params![profile.id.to_string(),profile.name,provider_name(&profile.provider),profile.created_at.to_rfc3339(),reference.source_id,reference.config_dir,reference.config_env],
        )?;
        tx.commit()?;
        Ok(profile)
    }

    /// Pause an endpoint, or enable it again with `None`. Nothing else about
    /// it changes. False when there is no such profile.
    pub fn set_endpoint_disabled(
        &self,
        id: Uuid,
        disabled: Option<&EndpointDisabled>,
    ) -> Result<bool> {
        let value = disabled
            .map(|pause| serde_json::to_string(pause).map_err(conversion_error))
            .transpose()?;
        Ok(self.connection.lock().expect("sqlite lock").execute(
            "UPDATE endpoint_profiles SET disabled=?1 WHERE id=?2",
            params![value, id.to_string()],
        )? == 1)
    }

    pub fn delete_endpoint_profile(&self, id: Uuid) -> Result<bool> {
        // Sessions retain their immutable profile snapshot even when a template is deleted.
        Ok(self.connection.lock().expect("sqlite lock").execute(
            "DELETE FROM endpoint_profiles WHERE id=?1",
            [id.to_string()],
        )? == 1)
    }
}

/// The key header as stored: JSON, or NULL for the protocol's own.
fn key_header(p: &EndpointProfile) -> Result<Option<String>> {
    p.key_header
        .as_ref()
        .map(|header| serde_json::to_string(header).map_err(conversion_error))
        .transpose()
}

#[derive(Debug, Clone)]
pub struct EndpointOutcome {
    pub endpoint: Uuid,
    pub at: i64,
    pub failure: Option<String>,
    pub retry_at: Option<i64>,
}

impl Store {
    /// Keep a bounded sample per endpoint across scheduler and reviewer restarts.
    pub fn record_endpoint_outcome(&self, outcome: EndpointOutcome) -> Result<()> {
        let mut connection = self.connection.lock().expect("sqlite lock");
        let tx = connection.transaction()?;
        let endpoint = outcome.endpoint.to_string();
        tx.execute(
            "INSERT INTO endpoint_outcomes(endpoint_id,at,failure,retry_at)
             SELECT id,?2,?3,?4 FROM endpoint_profiles WHERE id=?1",
            params![endpoint, outcome.at, outcome.failure, outcome.retry_at],
        )?;
        tx.execute(
            "DELETE FROM endpoint_outcomes WHERE endpoint_id=?1 AND id < (
                SELECT id FROM endpoint_outcomes WHERE endpoint_id=?1 ORDER BY id DESC LIMIT 1 OFFSET 31
             )",
            [endpoint],
        )?;
        tx.commit()
    }

    pub fn clear_endpoint_outcomes(&self, endpoint: Uuid) -> Result<bool> {
        let changed = self.connection.lock().expect("sqlite lock").execute(
            "DELETE FROM endpoint_outcomes WHERE endpoint_id=?1 AND failure IS NOT NULL",
            [endpoint.to_string()],
        )?;
        Ok(changed > 0)
    }

    pub fn endpoint_outcomes(&self, since: i64, now: i64) -> Result<Vec<EndpointOutcome>> {
        let connection = self.connection.lock().expect("sqlite lock");
        let mut query = connection.prepare(
            "SELECT endpoint_id,at,failure,retry_at FROM endpoint_outcomes
             WHERE at >= ?1 OR retry_at > ?2 ORDER BY id DESC",
        )?;
        query
            .query_map([since, now], |row| {
                Ok(EndpointOutcome {
                    endpoint: parse_uuid(row.get(0)?)?,
                    at: row.get(1)?,
                    failure: row.get(2)?,
                    retry_at: row.get(3)?,
                })
            })?
            .collect()
    }
}
