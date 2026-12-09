//! Role-based access control shared by the router API and NetCore Central.
//!
//! Two independent axes are enforced together:
//!   1. role → permission
//!   2. role → scope (platform / business / router)
//!
//! A router administrator never inherits Central platform permissions, even
//! if the same person holds a Central account. Tenant and scope checks are
//! enforced in the API and database layers; this module is the declarative
//! source of truth for the matrix.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    // Platform
    ManagePlatformSettings,
    ManageBusinesses,
    ManagePlans,
    ManageLicenses,
    ViewRevenue,
    ManageReleases,
    ManageSupport,
    // Business
    ViewNetwork,
    ManageInterfaces,
    ManageRouting,
    ManageFirewall,
    ManageDhcpDns,
    ManageVpn,
    ManageBandwidth,
    ManageHotspot,
    ManagePppoe,
    ManageRadius,
    ViewSubscribers,
    ManageSubscribers,
    ViewMonitoring,
    // Billing
    ViewBilling,
    ManagePackages,
    ManageInvoices,
    RecordPayments,
    ManageExpenses,
    ViewReports,
    ManageSmsWallet,
    // Administration
    ManageUsers,
    ManageRouters,
    ManageBackups,
    ManageUpdates,
    ManageSystemSettings,
    ViewAudit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    PlatformOwner,
    PlatformSupport,
    BusinessOwner,
    BusinessAdmin,
    NetworkTechnician,
    FinanceOfficer,
    ReadOnly,
    RouterAdmin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Platform,
    Business,
    Router,
}

impl Role {
    pub fn scope(self) -> Scope {
        match self {
            Role::PlatformOwner | Role::PlatformSupport => Scope::Platform,
            Role::BusinessOwner
            | Role::BusinessAdmin
            | Role::NetworkTechnician
            | Role::FinanceOfficer
            | Role::ReadOnly => Scope::Business,
            Role::RouterAdmin => Scope::Router,
        }
    }

    pub fn is_privileged(self) -> bool {
        matches!(
            self,
            Role::PlatformOwner | Role::BusinessOwner | Role::BusinessAdmin
        )
    }

    pub fn allows(self, permission: Permission) -> bool {
        use Permission::*;
        match self {
            Role::PlatformOwner => true,

            // Support is read-only plus ticket handling. No money, no plans,
            // no licence issuance, no network write access.
            Role::PlatformSupport => matches!(
                permission,
                ViewRevenue
                    | ViewMonitoring
                    | ManageSupport
                    | ViewAudit
                    | ViewBilling
                    | ViewSubscribers
                    | ViewNetwork
            ),

            Role::BusinessOwner => !matches!(
                permission,
                ManagePlatformSettings
                    | ManageBusinesses
                    | ManagePlans
                    | ManageLicenses
                    | ManageReleases
                    | ManageSupport
            ),

            Role::BusinessAdmin => matches!(
                permission,
                ViewNetwork
                    | ManageInterfaces
                    | ManageRouting
                    | ManageFirewall
                    | ManageDhcpDns
                    | ManageVpn
                    | ManageBandwidth
                    | ManageHotspot
                    | ManagePppoe
                    | ManageRadius
                    | ViewSubscribers
                    | ManageSubscribers
                    | ViewMonitoring
                    | ViewBilling
                    | ManagePackages
                    | ManageInvoices
                    | RecordPayments
                    | ManageExpenses
                    | ViewReports
                    | ManageSmsWallet
                    | ManageUsers
                    | ManageRouters
                    | ManageBackups
                    | ManageUpdates
                    | ManageSystemSettings
                    | ViewAudit
            ),

            Role::NetworkTechnician => matches!(
                permission,
                ViewNetwork
                    | ManageInterfaces
                    | ManageRouting
                    | ManageFirewall
                    | ManageDhcpDns
                    | ManageVpn
                    | ManageBandwidth
                    | ManageHotspot
                    | ManagePppoe
                    | ManageRadius
                    | ViewSubscribers
                    | ManageSubscribers
                    | ViewMonitoring
                    | ViewReports
            ),

            Role::FinanceOfficer => matches!(
                permission,
                ViewBilling
                    | ManagePackages
                    | ManageInvoices
                    | RecordPayments
                    | ManageExpenses
                    | ViewReports
                    | ManageSmsWallet
                    | ViewSubscribers
                    | ViewMonitoring
            ),

            Role::ReadOnly => matches!(
                permission,
                ViewNetwork
                    | ViewSubscribers
                    | ViewMonitoring
                    | ViewBilling
                    | ViewReports
                    | ViewAudit
            ),

            // Router-scoped. Network operations on one device only.
            Role::RouterAdmin => matches!(
                permission,
                ViewNetwork
                    | ManageInterfaces
                    | ManageRouting
                    | ManageFirewall
                    | ManageDhcpDns
                    | ManageVpn
                    | ManageBandwidth
                    | ManageHotspot
                    | ManagePppoe
                    | ManageRadius
                    | ViewSubscribers
                    | ManageSubscribers
                    | ViewMonitoring
                    | ManageBackups
                    | ManageUpdates
                    | ManageSystemSettings
                    | ViewAudit
            ),
        }
    }

    pub fn require(self, permission: Permission) -> crate::error::CoreResult<()> {
        if self.allows(permission) {
            Ok(())
        } else {
            Err(crate::error::CoreError::Forbidden(format!("{self:?}")))
        }
    }
}

/// Permissions that must be checked with an explicit second factor.
pub fn requires_mfa(permission: Permission) -> bool {
    matches!(
        permission,
        Permission::ManagePlatformSettings
            | Permission::ManageLicenses
            | Permission::ManageBusinesses
            | Permission::ManagePlans
            | Permission::ManageUsers
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_admin_has_no_platform_or_finance_power() {
        for p in [
            Permission::ManagePlatformSettings,
            Permission::ManageLicenses,
            Permission::ManageBusinesses,
            Permission::ManagePlans,
            Permission::ViewRevenue,
            Permission::RecordPayments,
            Permission::ManageUsers,
        ] {
            assert!(!Role::RouterAdmin.allows(p), "router admin must not {p:?}");
        }
        assert_eq!(Role::RouterAdmin.scope(), Scope::Router);
    }

    #[test]
    fn finance_officer_cannot_touch_the_firewall() {
        assert!(!Role::FinanceOfficer.allows(Permission::ManageFirewall));
        assert!(!Role::FinanceOfficer.allows(Permission::ManageRouting));
        assert!(Role::FinanceOfficer.allows(Permission::RecordPayments));
        assert!(Role::FinanceOfficer.allows(Permission::ManageInvoices));
    }

    #[test]
    fn technician_cannot_move_money() {
        assert!(!Role::NetworkTechnician.allows(Permission::RecordPayments));
        assert!(!Role::NetworkTechnician.allows(Permission::ManageInvoices));
        assert!(Role::NetworkTechnician.allows(Permission::ManageFirewall));
    }

    #[test]
    fn read_only_is_read_only() {
        let writes = [
            Permission::ManageInterfaces,
            Permission::ManageFirewall,
            Permission::RecordPayments,
            Permission::ManageUsers,
            Permission::ManageBackups,
        ];
        for p in writes {
            assert!(!Role::ReadOnly.allows(p));
        }
        assert!(Role::ReadOnly.allows(Permission::ViewMonitoring));
        assert!(Role::ReadOnly.allows(Permission::ViewReports));
    }

    #[test]
    fn platform_support_is_restricted() {
        assert!(!Role::PlatformSupport.allows(Permission::ManageLicenses));
        assert!(!Role::PlatformSupport.allows(Permission::ManagePlans));
        assert!(!Role::PlatformSupport.allows(Permission::ManageBusinesses));
        assert!(Role::PlatformSupport.allows(Permission::ManageSupport));
    }

    #[test]
    fn business_owner_cannot_administer_the_platform() {
        for p in [
            Permission::ManageBusinesses,
            Permission::ManageLicenses,
            Permission::ManagePlans,
            Permission::ManagePlatformSettings,
        ] {
            assert!(!Role::BusinessOwner.allows(p));
        }
        assert!(Role::BusinessOwner.allows(Permission::ManageFirewall));
    }

    #[test]
    fn every_role_can_read_something() {
        for role in [
            Role::PlatformOwner,
            Role::PlatformSupport,
            Role::BusinessOwner,
            Role::BusinessAdmin,
            Role::NetworkTechnician,
            Role::FinanceOfficer,
            Role::ReadOnly,
            Role::RouterAdmin,
        ] {
            assert!(
                role.allows(Permission::ViewMonitoring) || role.allows(Permission::ViewRevenue),
                "{role:?} has no read capability"
            );
        }
    }

    #[test]
    fn mfa_is_required_for_high_impact_actions() {
        assert!(requires_mfa(Permission::ManageLicenses));
        assert!(requires_mfa(Permission::ManageUsers));
        assert!(!requires_mfa(Permission::ViewMonitoring));
    }
}
