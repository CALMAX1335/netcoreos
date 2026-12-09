# OpenWrt package for the NetCore agent.
#
# This builds the Rust binary in a reproducible way for the target arch. The
# full buildroot is not used in development (see ENVIRONMENT-REPORT.md); this
# Makefile is consumed by the ImageBuilder CI job or a normal OpenWrt SDK.

include $(TOPDIR)/rules.mk

PKG_NAME:=netcore-agent
PKG_VERSION:=1.0.0
PKG_RELEASE:=1
PKG_LICENSE:=Apache-2.0
PKG_MAINTAINER:=NetCore OS

PKG_BUILD_DEPENDS:=rust/host
PKG_BUILD_PARALLEL:=1

include $(INCLUDE_DIR)/package.mk
include $(TOPDIR)/feeds/packages/lang/rust/rust-package.mk

define Package/netcore-agent
  SECTION:=net
  CATEGORY:=Network
  TITLE:=NetCore OS router agent
  DEPENDS:=+libgcc +uhttpd
  URL:=https://netcore.example/
endef

define Package/netcore-agent/description
  Local control plane for NetCore OS: HTTP API, billing, subscriber
  management and system adapters. Binds to loopback only.
endef

define Build/Prepare
	$(call Build/Prepare/Default)
	mkdir -p $(PKG_BUILD_DIR)
	$(CP) $(CURDIR)/../../../backend/Cargo.toml $(PKG_BUILD_DIR)/
	$(CP) $(CURDIR)/../../../backend/Cargo.lock $(PKG_BUILD_DIR)/ 2>/dev/null || true
	$(CP) $(CURDIR)/../../../backend/crates $(PKG_BUILD_DIR)/
	$(CP) $(CURDIR)/../../../database $(PKG_BUILD_DIR)/
endef

define Build/Compile
	$(call Rust/CargoBuild,--release --package netcore-agent)
endef

define Package/netcore-agent/install
	$(INSTALL_DIR) $(1)/usr/sbin
	$(INSTALL_BIN) $(PKG_BUILD_DIR)/target/$(RUSTC_TARGET_ARCH)/release/netcore-agent $(1)/usr/sbin/
	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) $(CURDIR)/../../../openwrt/overlay/etc/init.d/netcore $(1)/etc/init.d/netcore
	$(INSTALL_DIR) $(1)/etc/netcore
	$(INSTALL_DIR) $(1)/www/netcore
endef

$(eval $(call BuildPackage,netcore-agent))
