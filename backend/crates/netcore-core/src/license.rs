//! Editions, entitlements and signed licences.
//!
//! Licensing boundaries are deliberate and enforced here:
//!
//! * Community is free, needs no key and keeps every core router capability.
//! * Paid features are separate modules. An expired or absent licence can
//!   never remove core forwarding, firewall, DHCP/DNS, VPN or local admin.
//! * Verification is offline: the router holds only the Ed25519 public key.
//!   The private signing key lives in NetCore Central and nothing else.

use std::collections::HashSet;

use chrono::{DateTime, Duration, Utc};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    // Core — never gated, present in every edition including unlicensed.
    CoreNetwork,
    Firewall,
    DhcpDns,
    Vpn,
    Monitoring,
    // Professional modules.
    Hotspot,
    Pppoe,
    Radius,
    Billing,
    BandwidthAdvanced,
    Sms,
    CloudBackup,
    CentralMonitoring,
    // Enterprise modules.
    MultiRouter,
    CentralSubscribers,
    AdvancedApi,
    AuditAdvanced,
    HighAvailability,
}

impl Feature {
    pub const CORE: [Feature; 5] = [
        Feature::CoreNetwork,
        Feature::Firewall,
        Feature::DhcpDns,
        Feature::Vpn,
        Feature::Monitoring,
    ];

    pub fn is_core(self) -> bool {
        matches!(
            self,
            Feature::CoreNetwork
                | Feature::Firewall
                | Feature::DhcpDns
                | Feature::Vpn
                | Feature::Monitoring
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Feature::CoreNetwork => "core_network",
            Feature::Firewall => "firewall",
            Feature::DhcpDns => "dhcp_dns",
            Feature::Vpn => "vpn",
            Feature::Monitoring => "monitoring",
            Feature::Hotspot => "hotspot",
            Feature::Pppoe => "pppoe",
            Feature::Radius => "radius",
            Feature::Billing => "billing",
            Feature::BandwidthAdvanced => "bandwidth_advanced",
            Feature::Sms => "sms",
            Feature::CloudBackup => "cloud_backup",
            Feature::CentralMonitoring => "central_monitoring",
            Feature::MultiRouter => "multi_router",
            Feature::CentralSubscribers => "central_subscribers",
            Feature::AdvancedApi => "advanced_api",
            Feature::AuditAdvanced => "audit_advanced",
            Feature::HighAvailability => "high_availability",
        }
    }

    pub fn parse(s: &str) -> Option<Feature> {
        Some(match s {
            "core_network" => Feature::CoreNetwork,
            "firewall" => Feature::Firewall,
            "dhcp_dns" => Feature::DhcpDns,
            "vpn" => Feature::Vpn,
            "monitoring" => Feature::Monitoring,
            "hotspot" => Feature::Hotspot,
            "pppoe" => Feature::Pppoe,
            "radius" => Feature::Radius,
            "billing" => Feature::Billing,
            "bandwidth_advanced" => Feature::BandwidthAdvanced,
            "sms" => Feature::Sms,
            "cloud_backup" => Feature::CloudBackup,
            "central_monitoring" => Feature::CentralMonitoring,
            "multi_router" => Feature::MultiRouter,
            "central_subscribers" => Feature::CentralSubscribers,
            "advanced_api" => Feature::AdvancedApi,
            "audit_advanced" => Feature::AuditAdvanced,
            "high_availability" => Feature::HighAvailability,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edition {
    Community,
    Professional,
    Enterprise,
}

impl Edition {
    pub fn default_features(self) -> HashSet<Feature> {
        let mut set: HashSet<Feature> = Feature::CORE.into_iter().collect();
        if matches!(self, Edition::Professional | Edition::Enterprise) {
            set.extend([
                Feature::Hotspot,
                Feature::Pppoe,
                Feature::Radius,
                Feature::Billing,
                Feature::BandwidthAdvanced,
                Feature::Sms,
                Feature::CloudBackup,
                Feature::CentralMonitoring,
            ]);
        }
        if self == Edition::Enterprise {
            set.extend([
                Feature::MultiRouter,
                Feature::CentralSubscribers,
                Feature::AdvancedApi,
                Feature::AuditAdvanced,
                Feature::HighAvailability,
            ]);
        }
        set
    }
}

/// The signed payload. Field order is part of the signed byte sequence;
/// change it only with a licence format version bump.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseClaims {
    pub format: u32,
    pub license_id: String,
    pub business_id: String,
    pub plan_id: String,
    pub edition: Edition,
    pub features: Vec<Feature>,
    pub routers_max: u32,
    pub admins_max: u32,
    pub issued_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub grace_days: u32,
}

impl LicenseClaims {
    pub const FORMAT: u32 = 1;

    pub fn validate(&self) -> CoreResult<()> {
        if self.format != Self::FORMAT {
            return Err(CoreError::LicenseMalformed(format!(
                "unsupported format {}",
                self.format
            )));
        }
        if self.license_id.trim().is_empty() || self.business_id.trim().is_empty() {
            return Err(CoreError::LicenseMalformed(
                "missing license or business identifier".into(),
            ));
        }
        if self.routers_max == 0 {
            return Err(CoreError::LicenseMalformed(
                "router limit must be at least 1".into(),
            ));
        }
        for f in &self.features {
            if f.is_core() {
                continue;
            }
            if !self.edition.default_features().contains(f) {
                return Err(CoreError::LicenseMalformed(format!(
                    "feature {} is not part of edition {:?}",
                    f.as_str(),
                    self.edition
                )));
            }
        }
        Ok(())
    }

    pub fn canonical_bytes(&self) -> CoreResult<Vec<u8>> {
        serde_json::to_vec(self).map_err(|e| CoreError::LicenseMalformed(e.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedLicense {
    pub claims: LicenseClaims,
    pub signature: String, // hex, Ed25519 over canonical claims bytes
}

pub fn sign_license(claims: LicenseClaims, key: &SigningKey) -> CoreResult<SignedLicense> {
    claims.validate()?;
    let sig: Signature = key.sign(&claims.canonical_bytes()?);
    Ok(SignedLicense {
        claims,
        signature: hex::encode(sig.to_bytes()),
    })
}

/// Runtime entitlement state on a router or in Central.
#[derive(Debug, Clone)]
pub struct Entitlements {
    pub edition: Edition,
    pub features: HashSet<Feature>,
    pub license_id: Option<String>,
    pub business_id: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub routers_max: u32,
    pub admins_max: u32,
    /// False when the licence signature failed, is expired beyond grace, or
    /// is absent. Core features remain usable regardless.
    pub commercial_valid: bool,
    pub in_grace: bool,
}

impl Entitlements {
    /// Unlicensed Community. No server contact, no key, no expiry.
    pub fn community() -> Self {
        Self {
            edition: Edition::Community,
            features: Edition::Community.default_features(),
            license_id: None,
            business_id: None,
            expires_at: None,
            routers_max: 1,
            admins_max: 1,
            commercial_valid: true,
            in_grace: false,
        }
    }

    pub fn has(&self, feature: Feature) -> bool {
        if feature.is_core() {
            return true;
        }
        self.features.contains(&feature) && self.commercial_valid
    }

    pub fn verify(
        signed: &SignedLicense,
        public_key_hex: &str,
        now: DateTime<Utc>,
    ) -> CoreResult<Self> {
        signed.claims.validate()?;
        let key_bytes = hex::decode(public_key_hex)
            .map_err(|e| CoreError::LicenseMalformed(format!("public key: {e}")))?;
        let key_arr: [u8; 32] = key_bytes
            .try_into()
            .map_err(|_| CoreError::LicenseMalformed("public key must be 32 bytes".into()))?;
        let key = VerifyingKey::from_bytes(&key_arr)
            .map_err(|e| CoreError::LicenseMalformed(format!("public key: {e}")))?;
        let sig_bytes = hex::decode(&signed.signature)
            .map_err(|e| CoreError::LicenseMalformed(format!("signature: {e}")))?;
        let sig_arr: [u8; 64] = sig_bytes
            .try_into()
            .map_err(|_| CoreError::LicenseMalformed("signature must be 64 bytes".into()))?;
        let sig = Signature::from_bytes(&sig_arr);
        key.verify_strict(&signed.claims.canonical_bytes()?, &sig)
            .map_err(|_| CoreError::LicenseSignatureInvalid)?;

        let grace_end = signed
            .claims
            .expires_at
            .map(|e| e + Duration::days(i64::from(signed.claims.grace_days)));
        let expired = signed.claims.expires_at.map(|e| now > e).unwrap_or(false);
        let beyond_grace = grace_end.map(|g| now > g).unwrap_or(false);

        Ok(Self {
            edition: signed.claims.edition,
            features: signed.claims.features.iter().copied().collect(),
            license_id: Some(signed.claims.license_id.clone()),
            business_id: Some(signed.claims.business_id.clone()),
            expires_at: signed.claims.expires_at,
            routers_max: signed.claims.routers_max,
            admins_max: signed.claims.admins_max,
            commercial_valid: !beyond_grace,
            in_grace: expired && !beyond_grace,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::rngs::OsRng;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-09T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn claims(edition: Edition, expires: Option<DateTime<Utc>>) -> LicenseClaims {
        LicenseClaims {
            format: LicenseClaims::FORMAT,
            license_id: "NCL-0001".into(),
            business_id: "BIZ-0001".into(),
            plan_id: "pro-monthly".into(),
            edition,
            features: edition.default_features().into_iter().collect(),
            routers_max: 3,
            admins_max: 5,
            issued_at: now(),
            expires_at: expires,
            grace_days: 7,
        }
    }

    fn keypair() -> (SigningKey, String) {
        let sk = SigningKey::generate(&mut OsRng);
        let pk = hex::encode(sk.verifying_key().to_bytes());
        (sk, pk)
    }

    #[test]
    fn signed_license_verifies() {
        let (sk, pk) = keypair();
        let signed = sign_license(claims(Edition::Professional, None), &sk).unwrap();
        let e = Entitlements::verify(&signed, &pk, now()).unwrap();
        assert!(e.commercial_valid);
        assert!(e.has(Feature::Hotspot));
        assert!(e.has(Feature::Billing));
        assert!(!e.has(Feature::MultiRouter));
    }

    #[test]
    fn tampered_claims_fail_signature() {
        let (sk, pk) = keypair();
        let mut signed = sign_license(claims(Edition::Community, None), &sk).unwrap();
        signed.claims.features.push(Feature::Hotspot);
        // Community edition cannot contain Hotspot; validation rejects it.
        assert!(Entitlements::verify(&signed, &pk, now()).is_err());
    }

    #[test]
    fn tampered_limit_fails_signature() {
        let (sk, pk) = keypair();
        let mut signed = sign_license(claims(Edition::Professional, None), &sk).unwrap();
        signed.claims.routers_max = 9999;
        assert!(matches!(
            Entitlements::verify(&signed, &pk, now()),
            Err(CoreError::LicenseSignatureInvalid)
        ));
    }

    #[test]
    fn wrong_public_key_fails() {
        let (sk, _) = keypair();
        let (_, other_pk) = keypair();
        let signed = sign_license(claims(Edition::Professional, None), &sk).unwrap();
        assert!(Entitlements::verify(&signed, &other_pk, now()).is_err());
    }

    #[test]
    fn expiry_disables_paid_features_but_never_core() {
        let (sk, pk) = keypair();
        let expired = sign_license(
            claims(Edition::Professional, Some(now() - Duration::days(30))),
            &sk,
        )
        .unwrap();
        let e = Entitlements::verify(&expired, &pk, now()).unwrap();
        assert!(!e.commercial_valid);
        assert!(!e.has(Feature::Hotspot));
        assert!(!e.has(Feature::Billing));
        assert!(e.has(Feature::CoreNetwork));
        assert!(e.has(Feature::Firewall));
        assert!(e.has(Feature::Vpn));
    }

    #[test]
    fn grace_keeps_commercial_features_on() {
        let (sk, pk) = keypair();
        let exp = now() - Duration::days(2);
        let signed = sign_license(claims(Edition::Professional, Some(exp)), &sk).unwrap();
        let e = Entitlements::verify(&signed, &pk, now()).unwrap();
        assert!(e.in_grace);
        assert!(e.commercial_valid);
        assert!(e.has(Feature::Hotspot));
    }

    #[test]
    fn community_needs_no_license_and_has_core() {
        let e = Entitlements::community();
        assert!(e.has(Feature::CoreNetwork));
        assert!(e.has(Feature::Firewall));
        assert!(!e.has(Feature::Hotspot));
        assert!(e.commercial_valid);
    }

    #[test]
    fn edition_feature_sets_are_ordered_containers() {
        let pro = Edition::Professional.default_features();
        let ent = Edition::Enterprise.default_features();
        assert!(pro.contains(&Feature::Billing));
        assert!(!pro.contains(&Feature::MultiRouter));
        assert!(ent.contains(&Feature::MultiRouter));
        assert!(ent.is_superset(&pro));
    }
}
