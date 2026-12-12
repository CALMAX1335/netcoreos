//! Plans, signed licences and software releases.
//!
//! The Ed25519 private key exists only in this service. A router receives a
//! signed claims document and verifies it with the public key; no online check
//! is required, which is what lets Community run offline and paid modules work
//! through a temporary outage.

use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use netcore_api::auth::AuthUser;
use netcore_api::ApiError;
use netcore_core::license::{sign_license, Edition, Feature, LicenseClaims, SignedLicense};
use netcore_core::rbac::Permission;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::state::AppState;
use crate::CentralError;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/plans", get(list_plans).post(create_plan))
        .route("/plans/:id", axum::routing::patch(patch_plan))
        .route("/licenses", get(list_licenses).post(issue_license))
        .route("/licenses/:id", get(get_license))
        .route("/licenses/:id/revoke", post(revoke_license))
        .route("/license-public-key", get(license_public_key))
        .route("/releases", get(list_releases).post(create_release))
}

/// Public half of the licence signing key.
///
/// This is not a secret: routers verify licences offline with it. Exposing it
/// means a provisioning script can configure a router without reading anything
/// off the platform host.
pub async fn license_public_key(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    let guard = state
        .signing_key
        .read()
        .map_err(|_| CentralError::Api(ApiError::internal("signing key lock")))?;
    let Some(key) = guard.as_ref() else {
        return Err(CentralError::Api(ApiError::service_unavailable(
            "this deployment has no licence signing key; set NETCORE_LICENSE_SIGNING_KEY on the platform service",
        )));
    };
    Ok(Json(json!({
        "algorithm": "ed25519",
        "public_key": hex::encode(key.verifying_key().to_bytes()),
    })))
}

pub(crate) fn parse_edition(s: &str) -> Result<Edition, CentralError> {
    match s {
        "community" => Ok(Edition::Community),
        "professional" => Ok(Edition::Professional),
        "enterprise" => Ok(Edition::Enterprise),
        _ => Err(CentralError::Api(ApiError::validation(
            "edition must be community, professional or enterprise",
        ))),
    }
}

pub(crate) fn edition_str(e: Edition) -> &'static str {
    match e {
        Edition::Community => "community",
        Edition::Professional => "professional",
        Edition::Enterprise => "enterprise",
    }
}

pub(crate) fn features_from_json(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw).unwrap_or_default()
}

pub async fn list_plans(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::licensing_pg::list_plans(state, user).await;
    }
    state.require(&user, Permission::ViewBilling)?;
    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT id, name, edition, price_monthly_cents, price_quarterly_cents,
                    price_annual_cents, currency, routers_max, admins_max, sms_included,
                    features_json, support_level, active, created_at
             FROM subscription_plans ORDER BY edition, price_monthly_cents",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "name": r.get::<_, String>(1)?,
                    "edition": r.get::<_, String>(2)?,
                    "price_monthly_cents": r.get::<_, i64>(3)?,
                    "price_quarterly_cents": r.get::<_, i64>(4)?,
                    "price_annual_cents": r.get::<_, i64>(5)?,
                    "currency": r.get::<_, String>(6)?,
                    "routers_max": r.get::<_, i64>(7)?,
                    "admins_max": r.get::<_, i64>(8)?,
                    "sms_included": r.get::<_, i64>(9)?,
                    "features": features_from_json(&r.get::<_, String>(10)?),
                    "support_level": r.get::<_, String>(11)?,
                    "active": r.get::<_, i64>(12)? != 0,
                    "created_at": r.get::<_, String>(13)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!({ "plans": rows })))
}

#[derive(Deserialize)]
pub(crate) struct NewPlan {
    pub(crate) name: String,
    pub(crate) edition: String,
    #[serde(default)]
    pub(crate) price_monthly_cents: i64,
    #[serde(default)]
    pub(crate) price_quarterly_cents: i64,
    #[serde(default)]
    pub(crate) price_annual_cents: i64,
    #[serde(default = "default_currency")]
    pub(crate) currency: String,
    pub(crate) routers_max: i64,
    pub(crate) admins_max: i64,
    #[serde(default)]
    pub(crate) sms_included: i64,
    #[serde(default)]
    pub(crate) features: Vec<String>,
    #[serde(default = "default_support")]
    pub(crate) support_level: String,
}

fn default_currency() -> String {
    "KES".to_string()
}

fn default_support() -> String {
    "standard".to_string()
}

pub async fn create_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewPlan>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::licensing_pg::create_plan(state, user, req).await;
    }
    state.require(&user, Permission::ManagePlans)?;
    if state.scope(&user)?.is_some() {
        return Err(CentralError::Api(ApiError::forbidden(
            "only platform staff may define plans",
        )));
    }
    let edition = parse_edition(&req.edition)?;
    if req.name.trim().is_empty() {
        return Err(CentralError::Api(ApiError::validation("name is required")));
    }
    if req.routers_max < 1 || req.admins_max < 1 {
        return Err(CentralError::Api(ApiError::validation(
            "routers_max and admins_max must be at least 1",
        )));
    }
    if req.price_monthly_cents < 0 || req.price_quarterly_cents < 0 || req.price_annual_cents < 0 {
        return Err(CentralError::Api(ApiError::validation(
            "prices cannot be negative",
        )));
    }

    let allowed = edition.default_features();
    for f in &req.features {
        let Some(feature) = Feature::parse(f) else {
            return Err(CentralError::Api(ApiError::validation(format!(
                "unknown feature: {f}"
            ))));
        };
        if !feature.is_core() && !allowed.contains(&feature) {
            return Err(CentralError::Api(ApiError::validation(format!(
                "feature {f} is not part of the {edition:?} edition"
            ))));
        }
    }

    let id = format!("plan-{}", uuid::Uuid::new_v4());
    let now = Utc::now().to_rfc3339();
    state.db.with_conn(|c| {
        c.execute(
            "INSERT INTO subscription_plans
             (id, name, edition, price_monthly_cents, price_quarterly_cents, price_annual_cents,
              currency, routers_max, admins_max, sms_included, features_json, support_level, active, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, 1, ?13)",
            rusqlite::params![
                id,
                req.name.trim(),
                edition_str(edition),
                req.price_monthly_cents,
                req.price_quarterly_cents,
                req.price_annual_cents,
                req.currency,
                req.routers_max,
                req.admins_max,
                req.sms_included,
                serde_json::to_string(&req.features).unwrap_or_else(|_| "[]".into()),
                req.support_level,
                now
            ],
        )
    })?;
    state.audit(
        Some(&user),
        None,
        "plan.created",
        Some(&id),
        Some(req.name.trim()),
        None,
    );
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
pub(crate) struct PlanPatch {
    pub(crate) name: Option<String>,
    pub(crate) price_monthly_cents: Option<i64>,
    pub(crate) price_quarterly_cents: Option<i64>,
    pub(crate) price_annual_cents: Option<i64>,
    pub(crate) routers_max: Option<i64>,
    pub(crate) admins_max: Option<i64>,
    pub(crate) active: Option<bool>,
    pub(crate) support_level: Option<String>,
}

pub async fn patch_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<PlanPatch>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::licensing_pg::patch_plan(state, user, id, req).await;
    }
    state.require(&user, Permission::ManagePlans)?;
    if state.scope(&user)?.is_some() {
        return Err(CentralError::Api(ApiError::forbidden(
            "only platform staff may change plans",
        )));
    }
    let mut sets: Vec<String> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    if let Some(v) = req.name.filter(|v| !v.trim().is_empty()) {
        sets.push("name = ?".into());
        params.push(v.trim().to_string());
    }
    for (column, value) in [
        ("price_monthly_cents", req.price_monthly_cents),
        ("price_quarterly_cents", req.price_quarterly_cents),
        ("price_annual_cents", req.price_annual_cents),
        ("routers_max", req.routers_max),
        ("admins_max", req.admins_max),
    ] {
        if let Some(v) = value {
            if v < 0 {
                return Err(CentralError::Api(ApiError::validation(
                    "values cannot be negative",
                )));
            }
            sets.push(format!("{column} = ?"));
            params.push(v.to_string());
        }
    }
    if let Some(active) = req.active {
        sets.push("active = ?".into());
        params.push(if active { "1".into() } else { "0".into() });
    }
    if let Some(level) = req.support_level.filter(|v| !v.trim().is_empty()) {
        sets.push("support_level = ?".into());
        params.push(level.trim().to_string());
    }
    if sets.is_empty() {
        return Err(CentralError::Api(ApiError::validation("nothing to update")));
    }
    let assignments = sets
        .iter()
        .enumerate()
        .map(|(i, s)| s.replace('?', &format!("?{}", i + 1)))
        .collect::<Vec<_>>()
        .join(", ");
    let id_marker = format!("?{}", params.len() + 1);
    let sql = format!("UPDATE subscription_plans SET {assignments} WHERE id = {id_marker}");
    let mut values = params;
    values.push(id.clone());
    let changed = state
        .db
        .with_conn(|c| c.execute(&sql, rusqlite::params_from_iter(values.iter())))?;
    if changed == 0 {
        return Err(CentralError::Api(ApiError::not_found("plan not found")));
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
pub(crate) struct LicenseQuery {
    pub(crate) business_id: Option<String>,
    pub(crate) status: Option<String>,
}

pub async fn list_licenses(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<LicenseQuery>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::licensing_pg::list_licenses(state, user, q).await;
    }
    state.require(&user, Permission::ManageLicenses)?;
    let scope = state.scope(&user)?;
    let business = match (&scope, q.business_id) {
        (Some(id), _) => Some(id.clone()),
        (None, b) => b,
    };
    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT l.id, l.business_id, b.name, l.plan_id, p.name, l.status,
                    l.issued_at, l.expires_at, l.claims_json
             FROM licenses l
             JOIN businesses b ON b.id = l.business_id
             JOIN subscription_plans p ON p.id = l.plan_id
             WHERE (?1 IS NULL OR l.business_id = ?1)
               AND (?2 IS NULL OR l.status = ?2)
             ORDER BY l.issued_at DESC",
        )?;
        let rows = stmt
            .query_map(rusqlite::params![business, q.status], |r| {
                let claims: String = r.get(8)?;
                let parsed: Value = serde_json::from_str(&claims).unwrap_or(Value::Null);
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "business_id": r.get::<_, String>(1)?,
                    "business_name": r.get::<_, String>(2)?,
                    "plan_id": r.get::<_, String>(3)?,
                    "plan_name": r.get::<_, String>(4)?,
                    "status": r.get::<_, String>(5)?,
                    "issued_at": r.get::<_, String>(6)?,
                    "expires_at": r.get::<_, Option<String>>(7)?,
                    "edition": parsed.get("edition").cloned().unwrap_or(Value::Null),
                    "features": parsed.get("features").cloned().unwrap_or(Value::Null),
                    "routers_max": parsed.get("routers_max").cloned().unwrap_or(Value::Null),
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!({ "licenses": rows })))
}

pub async fn get_license(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::licensing_pg::get_license(state, user, id).await;
    }
    state.require(&user, Permission::ManageLicenses)?;
    let row = state.db.with_conn(|c| {
        c.query_row(
            "SELECT id, business_id, plan_id, claims_json, signature, issued_at, expires_at, status
             FROM licenses WHERE id = ?1",
            [&id],
            |r| {
                Ok((
                    r.get::<_, String>(1)?,
                    json!({
                        "id": r.get::<_, String>(0)?,
                        "business_id": r.get::<_, String>(1)?,
                        "plan_id": r.get::<_, String>(2)?,
                        "claims": serde_json::from_str::<Value>(&r.get::<_, String>(3)?)
                            .unwrap_or(Value::Null),
                        "signature": r.get::<_, String>(4)?,
                        "issued_at": r.get::<_, String>(5)?,
                        "expires_at": r.get::<_, Option<String>>(6)?,
                        "status": r.get::<_, String>(7)?,
                    }),
                ))
            },
        )
    });
    let (business_id, license) = match row {
        Ok(v) => v,
        Err(netcore_api::db::DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => {
            return Err(CentralError::Api(ApiError::not_found("licence not found")))
        }
        Err(e) => return Err(CentralError::from(e)),
    };
    state.assert_in_scope(&user, &business_id)?;
    Ok(Json(json!({ "license": license })))
}

#[derive(Deserialize)]
pub(crate) struct IssueRequest {
    pub(crate) business_id: String,
    pub(crate) plan_id: String,
    pub(crate) billing_period: String,
    /// Overrides the period-derived expiry. `null` means no expiry (lifetime).
    pub(crate) expires_in_days: Option<i64>,
    pub(crate) routers_max: Option<u32>,
    pub(crate) admins_max: Option<u32>,
    pub(crate) grace_days: Option<u32>,
    /// Extra modules to grant; must belong to the plan's edition.
    pub(crate) features: Option<Vec<String>>,
}

pub async fn issue_license(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<IssueRequest>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::licensing_pg::issue_license(state, user, req).await;
    }
    state.require(&user, Permission::ManageLicenses)?;
    if state.scope(&user)?.is_some() {
        return Err(CentralError::Api(ApiError::forbidden(
            "only platform staff may issue licences",
        )));
    }
    if !["monthly", "quarterly", "annual", "lifetime"].contains(&req.billing_period.as_str()) {
        return Err(CentralError::Api(ApiError::validation(
            "billing_period must be monthly, quarterly, annual or lifetime",
        )));
    }

    let plan = state.db.with_conn(|c| {
        c.query_row(
            "SELECT edition, features_json, routers_max, admins_max, name
                 FROM subscription_plans WHERE id = ?1 AND active = 1",
            [&req.plan_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
    })?;
    let Some((edition_str_raw, plan_features, plan_routers, plan_admins, plan_name)) = plan else {
        return Err(CentralError::Api(ApiError::not_found(
            "active plan not found",
        )));
    };
    let edition = parse_edition(&edition_str_raw)?;

    let business_status: Option<String> = state.db.with_conn(|c| {
        c.query_row(
            "SELECT status FROM businesses WHERE id = ?1",
            [&req.business_id],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            other => Err(other),
        })
    })?;
    let Some(business_status) = business_status else {
        return Err(CentralError::Api(ApiError::not_found("business not found")));
    };
    if business_status == "closed" {
        return Err(CentralError::Api(ApiError::conflict(
            "cannot license a closed business",
        )));
    }

    // Feature set: edition defaults, then the plan's extras, then the request's
    // extras. Anything outside the edition is refused rather than silently
    // granted.
    let mut features: HashSet<Feature> = edition.default_features();
    for raw in features_from_json(&plan_features)
        .into_iter()
        .chain(req.features.clone().unwrap_or_default())
    {
        let Some(feature) = Feature::parse(&raw) else {
            return Err(CentralError::Api(ApiError::validation(format!(
                "unknown feature: {raw}"
            ))));
        };
        if !feature.is_core() && !edition.default_features().contains(&feature) {
            return Err(CentralError::Api(ApiError::validation(format!(
                "feature {raw} is not part of the {edition:?} edition"
            ))));
        }
        features.insert(feature);
    }
    let mut features: Vec<Feature> = features.into_iter().collect();
    // Stable order keeps signed bytes deterministic for the same input.
    features.sort_by_key(|f| f.as_str());

    let now = Utc::now();
    let expires_at = match (&req.expires_in_days, req.billing_period.as_str()) {
        (Some(days), _) => Some(now + Duration::days((*days).clamp(1, 3650))),
        (None, "monthly") => Some(now + Duration::days(31)),
        (None, "quarterly") => Some(now + Duration::days(92)),
        (None, "annual") => Some(now + Duration::days(366)),
        (None, _) => None,
    };

    let claims = LicenseClaims {
        format: LicenseClaims::FORMAT,
        license_id: format!("NCL-{}", uuid::Uuid::new_v4()),
        business_id: req.business_id.clone(),
        plan_id: req.plan_id.clone(),
        edition,
        features,
        routers_max: req.routers_max.unwrap_or(plan_routers.max(1) as u32).max(1),
        admins_max: req.admins_max.unwrap_or(plan_admins.max(1) as u32).max(1),
        issued_at: now,
        expires_at,
        grace_days: req.grace_days.unwrap_or(7),
    };
    claims
        .validate()
        .map_err(|e| CentralError::Api(ApiError::from(e)))?;

    let signed: SignedLicense = {
        let guard = state
            .signing_key
            .read()
            .map_err(|_| CentralError::Api(ApiError::internal("signing key lock")))?;
        let Some(key) = guard.as_ref() else {
            return Err(CentralError::Api(ApiError::service_unavailable(
                "this deployment has no licence signing key; set NETCORE_LICENSE_SIGNING_KEY on the platform service",
            )));
        };
        sign_license(claims.clone(), key).map_err(|e| CentralError::Api(ApiError::from(e)))?
    };

    let claims_json = serde_json::to_string(&signed.claims)
        .map_err(|e| CentralError::Api(ApiError::internal(e.to_string())))?;
    let created = now.to_rfc3339();
    let license_row_id = signed.claims.license_id.clone();
    let business_id = req.business_id.clone();
    let period_end = claims
        .expires_at
        .map(|e| e.to_rfc3339())
        .unwrap_or_else(|| (now + Duration::days(36500)).to_rfc3339());
    let billing_period = req.billing_period.clone();
    let plan_id = req.plan_id.clone();

    state.db.with_conn(|c| {
        let tx = c.unchecked_transaction()?;
        // One active licence per business. Older ones stay for the record.
        tx.execute(
            "UPDATE licenses SET status = 'expired'
             WHERE business_id = ?1 AND status = 'active'",
            [&business_id],
        )?;
        tx.execute(
            "INSERT INTO licenses
             (id, business_id, plan_id, subscription_id, claims_json, signature,
              issued_at, expires_at, status, created_at)
             VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, 'active', ?6)",
            rusqlite::params![
                license_row_id.clone(),
                business_id.clone(),
                plan_id,
                claims_json,
                signed.signature.clone(),
                created,
                claims.expires_at.map(|e| e.to_rfc3339())
            ],
        )?;

        // Keep the subscription row in step with the licence.
        let existing: Option<String> = tx
            .query_row(
                "SELECT id FROM subscriptions WHERE business_id = ?1 AND status = 'active'
                 ORDER BY created_at DESC LIMIT 1",
                [&business_id],
                |r| r.get(0),
            )
            .map(Some)
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok(None),
                other => Err(other),
            })?;
        match existing {
            Some(sub_id) => {
                tx.execute(
                    "UPDATE subscriptions SET plan_id = ?1, billing_period = ?2,
                        current_period_end = ?3 WHERE id = ?4",
                    rusqlite::params![plan_id, billing_period, period_end, sub_id],
                )?;
            }
            None => {
                tx.execute(
                    "INSERT INTO subscriptions
                     (id, business_id, plan_id, status, billing_period, started_at, current_period_end, created_at)
                     VALUES (?1, ?2, ?3, 'active', ?4, ?5, ?6, ?5)",
                    rusqlite::params![
                        uuid::Uuid::new_v4().to_string(),
                        business_id,
                        plan_id,
                        billing_period,
                        created,
                        period_end
                    ],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    })?;

    state.audit(
        Some(&user),
        Some(&business_id),
        "license.issued",
        Some(&license_row_id),
        Some(&format!("{plan_name} {}", req.billing_period)),
        None,
    );

    // Same shape as GET /licenses/:id so the console can render the issued
    // licence without a second round trip. Keep the two in step.
    Ok(Json(json!({
        "license": {
            "id": license_row_id,
            "business_id": business_id,
            "plan_id": req.plan_id,
            "claims": signed.claims,
            "signature": signed.signature,
            "issued_at": created,
            "expires_at": claims.expires_at.map(|e| e.to_rfc3339()),
            "status": "active",
        }
    })))
}

pub async fn revoke_license(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::licensing_pg::revoke_license(state, user, id).await;
    }
    state.require(&user, Permission::ManageLicenses)?;
    if state.scope(&user)?.is_some() {
        return Err(CentralError::Api(ApiError::forbidden(
            "only platform staff may revoke a licence",
        )));
    }
    let changed = state.db.with_conn(|c| {
        c.execute(
            "UPDATE licenses SET status = 'revoked' WHERE id = ?1 AND status <> 'revoked'",
            [&id],
        )
    })?;
    if changed == 0 {
        return Err(CentralError::Api(ApiError::not_found(
            "licence not found or already revoked",
        )));
    }
    state.audit(Some(&user), None, "license.revoked", Some(&id), None, None);
    Ok(Json(json!({ "ok": true, "status": "revoked" })))
}

pub async fn list_releases(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::licensing_pg::list_releases(state, user).await;
    }
    state.require(&user, Permission::ViewMonitoring)?;
    let rows = state.db.with_conn(|c| {
        let mut stmt = c.prepare(
            "SELECT id, version, channel, notes, manifest_url, published_at, created_at
             FROM software_releases ORDER BY created_at DESC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, String>(0)?,
                    "version": r.get::<_, String>(1)?,
                    "channel": r.get::<_, String>(2)?,
                    "notes": r.get::<_, Option<String>>(3)?,
                    "manifest_url": r.get::<_, Option<String>>(4)?,
                    "published_at": r.get::<_, Option<String>>(5)?,
                    "created_at": r.get::<_, String>(6)?,
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!({ "releases": rows })))
}

#[derive(Deserialize)]
pub(crate) struct NewRelease {
    pub(crate) version: String,
    pub(crate) channel: String,
    pub(crate) notes: Option<String>,
    pub(crate) manifest_url: Option<String>,
}

pub async fn create_release(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewRelease>,
) -> Result<Json<Value>, CentralError> {
    if state.pg.is_some() {
        return super::licensing_pg::create_release(state, user, req).await;
    }
    state.require(&user, Permission::ManageReleases)?;
    if state.scope(&user)?.is_some() {
        return Err(CentralError::Api(ApiError::forbidden(
            "only platform staff may publish releases",
        )));
    }
    if req.version.trim().is_empty() {
        return Err(CentralError::Api(ApiError::validation(
            "version is required",
        )));
    }
    if !["stable", "beta", "nightly"].contains(&req.channel.as_str()) {
        return Err(CentralError::Api(ApiError::validation(
            "channel must be stable, beta or nightly",
        )));
    }
    // A release without a manifest is a note, not a publishable artefact.
    // That is recorded honestly rather than pointed at a guessed URL.
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    state.db.with_conn(|c| {
        c.execute(
            "INSERT INTO software_releases
             (id, version, channel, notes, manifest_url, published_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                id,
                req.version.trim(),
                req.channel,
                req.notes,
                req.manifest_url,
                req.manifest_url.as_ref().map(|_| now.clone()),
                now
            ],
        )
    })?;
    state.audit(
        Some(&user),
        None,
        "release.created",
        Some(&id),
        Some(&format!("{} {}", req.version.trim(), req.channel)),
        None,
    );
    Ok(Json(json!({
        "id": id,
        "published": req.manifest_url.is_some(),
        "note": if req.manifest_url.is_none() {
            "recorded without a manifest URL; routers will not see it as an update"
        } else {
            "recorded"
        }
    })))
}
