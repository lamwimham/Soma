use agent_plugin_sdk::manifest::{ManifestSchemaVersion, PluginManifest, PluginRuntime};
use serde_json::{json, Value};

const VERSIONED: &str = include_str!("fixtures/manifest-v1.json");
const LEGACY: &str = include_str!("fixtures/manifest-legacy.json");

#[test]
fn v1_preserves_the_public_json_shape() {
    let fixture: Value = serde_json::from_str(VERSIONED).unwrap();
    let manifest: PluginManifest = serde_json::from_str(VERSIONED).unwrap();

    assert_eq!(manifest.schema_version, ManifestSchemaVersion::V1);
    assert_eq!(serde_json::to_value(&manifest).unwrap(), fixture);
}

#[test]
fn legacy_manifests_use_v1_defaults_and_write_an_explicit_version() {
    let manifest: PluginManifest = serde_json::from_str(LEGACY).unwrap();

    assert_eq!(manifest.schema_version, ManifestSchemaVersion::V1);
    assert_eq!(manifest.description, None);
    assert!(manifest.capabilities.is_empty());
    assert!(manifest.dependencies.is_empty());
    let PluginRuntime::Wasm { entry_func, .. } = &manifest.runtime else {
        panic!("expected a Wasm fixture");
    };
    assert_eq!(entry_func, "_start");

    let migrated = serde_json::to_value(&manifest).unwrap();
    assert_eq!(migrated["schemaVersion"], 1);
    assert_eq!(
        serde_json::from_value::<PluginManifest>(migrated).unwrap(),
        manifest
    );
}

#[test]
fn mcp_and_all_declared_capabilities_keep_their_wire_names() {
    let mut fixture: Value = serde_json::from_str(VERSIONED).unwrap();
    fixture["runtime"] = json!({
        "type": "mcp", "transport": "streamable-http", "endpoint": "https://example.test/mcp"
    });
    fixture["capabilities"] = json!([
        "memory_read",
        "memory_write",
        "llm_invoke",
        "network_outbound",
        "filesystem_read_write",
        "process_spawn"
    ]);

    let manifest: PluginManifest = serde_json::from_value(fixture.clone()).unwrap();
    assert_eq!(serde_json::to_value(manifest).unwrap(), fixture);
}

#[test]
fn rejects_unsupported_versions_and_invalid_capabilities() {
    let fixture: Value = serde_json::from_str(VERSIONED).unwrap();

    // 缺失版本才适用旧版默认值，显式的无效版本不能降级为 v1。
    for version in [json!(0), json!(2), json!("1"), Value::Null] {
        let mut invalid = fixture.clone();
        invalid["schemaVersion"] = version;
        assert!(serde_json::from_value::<PluginManifest>(invalid).is_err());
    }
    let mut invalid = fixture;
    invalid["capabilities"] = json!(["memory_read", "unrecognized_access"]);
    assert!(serde_json::from_value::<PluginManifest>(invalid).is_err());
}

#[test]
fn rejects_missing_required_fields_and_unknown_runtime_tags() {
    let fixture: Value = serde_json::from_str(VERSIONED).unwrap();
    for field in ["id", "version", "name", "runtime"] {
        let mut invalid = fixture.clone();
        invalid.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<PluginManifest>(invalid).is_err(),
            "{field}"
        );
    }
    let mut invalid = fixture;
    invalid["runtime"]["type"] = json!("unknown");
    assert!(serde_json::from_value::<PluginManifest>(invalid).is_err());
}
