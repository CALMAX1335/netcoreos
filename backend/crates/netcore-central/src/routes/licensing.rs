//! Plans, signed licences and software releases.
//!
//! Platform staff operations. Business sessions get 403 from the permission
//! check or from `require_platform`; none of these statements run on the
//! BYPASSRLS connection for a tenant. Signing stays in memory and unchanged.
//! The Ed25519 private key exists only in this service. A router receives a
//! signed claims document and verifies it with the public key; no online check
//! is required, which is what lets Community run offline and paid modules work
//! through a temporary outage.

use std::collections::HashSet;

use axum::extract::{Path, Query, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use netcore_api::auth::AuthUser;
use netcore_api::ApiError;
use netcore_core::license::{sign_license, Edition, Feature, LicenseClaims, SignedLicense};
use netcore_core::rbac::Permission;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_postgres::Row;

use crate::pg::{LicenseWrite, PgDb};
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

#[derive(Deserialize)]
pub(crate) struct LicenseQuery {
    pub(crate) business_id: Option<String>,
    pub(crate) status: Option<String>,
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

#[derive(Deserialize)]
pub(crate) struct NewRelease {
    pub(crate) version: String,
    pub(crate) channel: String,
    pub(crate) notes: Option<String>,
    pub(crate) manifest_url: Option<String>,
}

fn ts(row: &Row, i: usize) -> String {
    row.get::<_, DateTime<Utc>>(i).to_rfc3339()
}

fn opt_ts(row: &Row, i: usize) -> Option<String> {
    row.get::<_, Option<DateTime<Utc>>>(i)
        .map(|t| t.to_rfc3339())
}

fn pg_of(state: &AppState) -> &PgDb {
    &state.pg
}

pub async fn list_plans(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewBilling)?;
    let rows = pg_of(&state)
        .query(
            "SELECT id, name, edition, price_monthly_cents, price_quarterly_cents,
                    price_annual_cents, currency, routers_max, admins_max, sms_included,
                    features_json::text, support_level, active, created_at
             FROM subscription_plans ORDER BY edition, price_monthly_cents",
            &[],
        )
        .await?;
    let rows = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "name": r.get::<_, String>(1),
                "edition": r.get::<_, String>(2),
                "price_monthly_cents": r.get::<_, i64>(3),
                "price_quarterly_cents": r.get::<_, i64>(4),
                "price_annual_cents": r.get::<_, i64>(5),
                "currency": r.get::<_, String>(6),
                "routers_max": r.get::<_, i32>(7),
                "admins_max": r.get::<_, i32>(8),
                "sms_included": r.get::<_, i32>(9),
                "features": features_from_json(&r.get::<_, String>(10)),
                "support_level": r.get::<_, String>(11),
                "active": r.get::<_, bool>(12),
                "created_at": ts(&r, 13),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "plans": rows })))
}

pub async fn create_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewPlan>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManagePlans)?;
    state.require_platform(&user)?;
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
    let features_json = serde_json::to_string(&req.features).unwrap_or_else(|_| "[]".into());
    let routers_max = i32::try_from(req.routers_max)
        .map_err(|_| CentralError::Api(ApiError::validation("routers_max is out of range")))?;
    let admins_max = i32::try_from(req.admins_max)
        .map_err(|_| CentralError::Api(ApiError::validation("admins_max is out of range")))?;
    let sms_included = i32::try_from(req.sms_included)
        .map_err(|_| CentralError::Api(ApiError::validation("sms_included is out of range")))?;
    pg_of(&state)
        .execute(
            "INSERT INTO subscription_plans
             (id, name, edition, price_monthly_cents, price_quarterly_cents, price_annual_cents,
              currency, routers_max, admins_max, sms_included, features_json, support_level)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11::text::jsonb, $12)",
            &[
                &id,
                &req.name.trim(),
                &edition_str(edition),
                &req.price_monthly_cents,
                &req.price_quarterly_cents,
                &req.price_annual_cents,
                &req.currency,
                &routers_max,
                &admins_max,
                &sms_included,
                &features_json,
                &req.support_level,
            ],
        )
        .await?;
    state
        .audit(
            Some(&user),
            None,
            "plan.created",
            Some(&id),
            Some(req.name.trim()),
            None,
        )
        .await;
    Ok(Json(json!({ "id": id })))
}

pub async fn patch_plan(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
    Json(req): Json<PlanPatch>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManagePlans)?;
    state.require_platform(&user)?;

    let mut sets: Vec<String> = Vec::new();
    let mut values: Vec<String> = Vec::new();
    if let Some(v) = req.name.filter(|v| !v.trim().is_empty()) {
        sets.push("name".into());
        values.push(v.trim().to_string());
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
            sets.push(column.into());
            values.push(v.to_string());
        }
    }
    if let Some(active) = req.active {
        sets.push("active".into());
        values.push(if active {
            "true".into()
        } else {
            "false".into()
        });
    }
    if let Some(level) = req.support_level.filter(|v| !v.trim().is_empty()) {
        sets.push("support_level".into());
        values.push(level.trim().to_string());
    }
    if sets.is_empty() {
        return Err(CentralError::Api(ApiError::validation("nothing to update")));
    }

    let assignments = sets
        .iter()
        .enumerate()
        .map(|(i, column)| {
            let cast = match column.as_str() {
                "price_monthly_cents" | "price_quarterly_cents" | "price_annual_cents" => {
                    "::text::bigint"
                }
                "routers_max" | "admins_max" => "::text::integer",
                "active" => "::text::boolean",
                _ => "",
            };
            format!("{column} = ${}{cast}", i + 1)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "UPDATE subscription_plans SET {assignments} WHERE id = ${}",
        values.len() + 1
    );
    let mut params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> =
        Vec::with_capacity(values.len() + 1);
    for v in &values {
        params.push(v);
    }
    params.push(&id);

    let changed = pg_of(&state).execute(&sql, &params).await?;
    if changed == 0 {
        return Err(CentralError::Api(ApiError::not_found("plan not found")));
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn list_licenses(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<LicenseQuery>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageLicenses)?;
    state.require_platform(&user)?;
    let business = q.business_id.as_deref();
    let status = q.status.as_deref();

    let rows = pg_of(&state)
        .query(
            "SELECT l.id, l.business_id, b.name, l.plan_id, p.name, l.status,
                    l.issued_at, l.expires_at, l.claims_json::text
             FROM licenses l
             JOIN businesses b ON b.id = l.business_id
             JOIN subscription_plans p ON p.id = l.plan_id
             WHERE ($1::text IS NULL OR l.business_id = $1)
               AND ($2::text IS NULL OR l.status = $2)
             ORDER BY l.issued_at DESC",
            &[&business, &status],
        )
        .await?;
    let rows = rows
        .into_iter()
        .map(|r| {
            let claims: Value = serde_json::from_str(&r.get::<_, String>(8)).unwrap_or(Value::Null);
            json!({
                "id": r.get::<_, String>(0),
                "business_id": r.get::<_, String>(1),
                "business_name": r.get::<_, String>(2),
                "plan_id": r.get::<_, String>(3),
                "plan_name": r.get::<_, String>(4),
                "status": r.get::<_, String>(5),
                "issued_at": ts(&r, 6),
                "expires_at": opt_ts(&r, 7),
                "edition": claims.get("edition").cloned().unwrap_or(Value::Null),
                "features": claims.get("features").cloned().unwrap_or(Value::Null),
                "routers_max": claims.get("routers_max").cloned().unwrap_or(Value::Null),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "licenses": rows })))
}

pub async fn get_license(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<String>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageLicenses)?;
    state.require_platform(&user)?;
    let Some(r) = pg_of(&state)
        .query_opt(
            "SELECT id, business_id, plan_id, claims_json::text, signature, issued_at,
                    expires_at, status
             FROM licenses WHERE id = $1",
            &[&id],
        )
        .await?
    else {
        return Err(CentralError::Api(ApiError::not_found("licence not found")));
    };
    state.assert_in_scope(&user, &r.get::<_, String>(1))?;
    let license = json!({
        "id": r.get::<_, String>(0),
        "business_id": r.get::<_, String>(1),
        "plan_id": r.get::<_, String>(2),
        "claims": serde_json::from_str::<Value>(&r.get::<_, String>(3)).unwrap_or(Value::Null),
        "signature": r.get::<_, String>(4),
        "issued_at": ts(&r, 5),
        "expires_at": opt_ts(&r, 6),
        "status": r.get::<_, String>(7),
    });
    Ok(Json(json!({ "license": license })))
}

pub async fn issue_license(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<IssueRequest>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageLicenses)?;
    state.require_platform(&user)?;
    if !["monthly", "quarterly", "annual", "lifetime"].contains(&req.billing_period.as_str()) {
        return Err(CentralError::Api(ApiError::validation(
            "billing_period must be monthly, quarterly, annual or lifetime",
        )));
    }

    let Some(plan) = pg_of(&state)
        .query_opt(
            "SELECT edition, features_json::text, routers_max, admins_max, name
             FROM subscription_plans WHERE id = $1 AND active = TRUE",
            &[&req.plan_id],
        )
        .await?
    else {
        return Err(CentralError::Api(ApiError::not_found(
            "active plan not found",
        )));
    };
    let edition_str_raw: String = plan.get(0);
    let plan_features: String = plan.get(1);
    let plan_routers: i32 = plan.get(2);
    let plan_admins: i32 = plan.get(3);
    let plan_name: String = plan.get(4);
    let edition = parse_edition(&edition_str_raw)?;

    let Some(business_status) = pg_of(&state)
        .query_opt(
            "SELECT status FROM businesses WHERE id = $1",
            &[&req.business_id],
        )
        .await?
        .map(|r| r.get::<_, String>(0))
    else {
        return Err(CentralError::Api(ApiError::not_found("business not found")));
    };
    if business_status == "closed" {
        return Err(CentralError::Api(ApiError::conflict(
            "cannot license a closed business",
        )));
    }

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
        .unwrap_or_else(|| now + Duration::days(36500));

    pg_of(&state)
        .write_license(&LicenseWrite {
            id: &license_row_id,
            business_id: &business_id,
            plan_id: &req.plan_id,
            claims_json: &claims_json,
            signature: &signed.signature,
            issued_at: now,
            expires_at: claims.expires_at,
            period_end,
            billing_period: &req.billing_period,
        })
        .await?;

    state
        .audit(
            Some(&user),
            Some(&business_id),
            "license.issued",
            Some(&license_row_id),
            Some(&format!("{plan_name} {}", req.billing_period)),
            None,
        )
        .await;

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
    state.require(&user, Permission::ManageLicenses)?;
    state.require_platform(&user)?;
    let changed = pg_of(&state)
        .execute(
            "UPDATE licenses SET status = 'revoked' WHERE id = $1 AND status <> 'revoked'",
            &[&id],
        )
        .await?;
    if changed == 0 {
        return Err(CentralError::Api(ApiError::not_found(
            "licence not found or already revoked",
        )));
    }
    state
        .audit(Some(&user), None, "license.revoked", Some(&id), None, None)
        .await;
    Ok(Json(json!({ "ok": true, "status": "revoked" })))
}

pub async fn list_releases(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ViewMonitoring)?;
    let rows = pg_of(&state)
        .query(
            "SELECT id, version, channel, notes, manifest_url, published_at, created_at
             FROM software_releases ORDER BY created_at DESC",
            &[],
        )
        .await?;
    let rows = rows
        .into_iter()
        .map(|r| {
            json!({
                "id": r.get::<_, String>(0),
                "version": r.get::<_, String>(1),
                "channel": r.get::<_, String>(2),
                "notes": r.get::<_, Option<String>>(3),
                "manifest_url": r.get::<_, Option<String>>(4),
                "published_at": opt_ts(&r, 5),
                "created_at": ts(&r, 6),
            })
        })
        .collect::<Vec<_>>();
    Ok(Json(json!({ "releases": rows })))
}

pub async fn create_release(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<NewRelease>,
) -> Result<Json<Value>, CentralError> {
    state.require(&user, Permission::ManageReleases)?;
    state.require_platform(&user)?;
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
    let id = uuid::Uuid::new_v4().to_string();
    let published = req.manifest_url.as_ref().map(|_| Utc::now());
    pg_of(&state)
        .execute(
            "INSERT INTO software_releases
             (id, version, channel, notes, manifest_url, published_at)
             VALUES ($1, $2, $3, $4, $5, $6)",
            &[
                &id,
                &req.version.trim(),
                &req.channel,
                &req.notes,
                &req.manifest_url,
                &published,
            ],
        )
        .await?;
    state
        .audit(
            Some(&user),
            None,
            "release.created",
            Some(&id),
            Some(&format!("{} {}", req.version.trim(), req.channel)),
            None,
        )
        .await;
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
