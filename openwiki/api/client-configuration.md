---
type: client deployment contract
title: RustDesk client configuration and deployment
description: Configuration precedence, encoded/server configuration formats, bundle boundaries, and applying relay changes to installed clients.
tags: [rustdesk, client-configuration, deployment]
---

# RustDesk client configuration and deployment

`admin_client_config.rs`, `admin_relay.rs`, and `client.rs` generate configuration for an already-installed official RustDesk client. They do not generate, rename, compile, or sign a client executable.

## Endpoint and relay selection

The generated `config.json` uses `custom-rendezvous-server`, `relay-server`, `api-server`, `key`, `no-pin`, and optionally `custom-app-name`. ID server uses configured `ID_SERVER` and falls back to `RELAY_HOST`; API URL uses explicit `API_SERVER` or derives `http://<id-host>:21114`. An explicit API URL must be HTTP(S), and host inputs reject whitespace/control characters.

Relay choice happens while generating configuration: device-group `relay_region`, then the device's last-IP GeoIP country, then first configured relay, then legacy fallback. Relay entries omit the default `21117` port when formatted; settings reject blank hosts/zero ports and normalize region values. A device selector applies group then GeoIP selection, an explicit IP selector uses GeoIP then first relay, and no selector uses first relay. `last_ip` comes from heartbeat/sysinfo. Changing relay configuration, a group's region, or GeoIP data does **not** change a client that already has configuration; regenerate and reapply it to the installed client.

## Delivery formats

The administrative client-config response includes a plain key/value representation and a reverse-base64url JSON string compatible with RustDesk `ServerConfig.encode()` for import or `--config`. The downloadable endpoint sends `config.json` as an attachment. A generated bundle is a tar.gz containing config, configuration string, platform application scripts, README, and manifest.

The bundle is configuration-only: it excludes RustDesk binaries, custom code signing, application identity changes, and Pro licensing/services. It is safe to use in deployment scripts only after the official client is installed. API access to the download/config management endpoints is authenticated and permission gated.

## Change surface and validation

When extending a client setting: update settings schema/validation, `build_client_config`, encoded-string/bundle generation, the frontend API/settings UI, and a narrow route/helper test. Named integration coverage is `relay_config_roundtrip`, `relay_region_roundtrip`, `relay_geoip_pick_by_group`, and `relay_geoip_config_no_param_uses_first`; unit coverage exercises API URL derivation and safe bundle names/content. The full product boundary is maintained in [Product scope and compatibility](../architecture/product-scope.md).
