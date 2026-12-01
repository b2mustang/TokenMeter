//! S11. Exercise the public storage boundary with synthetic private inputs.
use std::fs;
use tokenmeter_core::quota::QuotaKey;
use tokenmeter_core::storage::{
    Coverage, Provider, ScopeKind, SourceKind, SourceRegistration, Store, scoped_identity,
};
use tokenmeter_core::usage::RegistryLabel;
use uuid::Uuid;

#[test]
fn private_labels_are_rejected_without_echoing_or_persisting_them() {
    let path = std::env::temp_dir().join(format!("tokenmeter-privacy-{}.sqlite", Uuid::new_v4()));
    let mut store = Store::open(&path).unwrap();
    let source = SourceRegistration {
        id: Uuid::new_v4(),
        host: Uuid::new_v4(),
        scope: Uuid::new_v4(),
        provider: Provider::Codex,
        scope_kind: ScopeKind::UnknownIsolated,
        kind: SourceKind::Log,
        coverage: Coverage::RequestEvents,
        consented_at_ms: 0,
        adapter_version: 1,
    };
    store.register_source(&source).unwrap();
    let canaries = [
        "synthetic prompt/response",
        "Bearer synthetic-test-only",
        "/synthetic/private/path",
    ];
    for canary in canaries {
        let errors = [
            RegistryLabel::new(canary).err().unwrap(),
            QuotaKey::new(canary).unwrap_err(),
        ];
        for error in errors {
            assert!(!format!("{error:?} {error}").contains(canary));
        }
    }
    for file in [&path, &path.with_extension("sqlite-wal")] {
        let contents = fs::read(file).unwrap();
        for canary in canaries {
            assert!(
                !contents
                    .windows(canary.len())
                    .any(|window| window == canary.as_bytes())
            );
        }
    }
    drop(store);
    fs::remove_file(path).unwrap();
}

#[test]
fn identities_are_bound_to_key_namespace_and_field_boundaries() {
    let source = Uuid::from_u128(7);
    let first = scoped_identity(&[1; 32], source, &[b"ab", b"c"]);
    assert_eq!(first, scoped_identity(&[1; 32], source, &[b"ab", b"c"]));
    assert_ne!(first, scoped_identity(&[2; 32], source, &[b"ab", b"c"]));
    assert_ne!(
        first,
        scoped_identity(&[1; 32], Uuid::from_u128(8), &[b"ab", b"c"])
    );
    assert_ne!(first, scoped_identity(&[1; 32], source, &[b"a", b"bc"]));
}
