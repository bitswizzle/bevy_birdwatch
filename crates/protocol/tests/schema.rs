//! Pins the committed JSON Schemas to the protocol's types. Run it with
//! `cargo test -p birdwatch-protocol --features schema`, and with `BIRDWATCH_BLESS=1` to
//! rewrite them after changing the types.

use std::path::Path;

use birdwatch_protocol::{Request, Response, Session};
use schemars::{schema_for, Schema};

/// Checks `schema` against the committed file `name`, or rewrites it when blessing.
fn check(name: &str, schema: Schema) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("schema").join(name);
    let generated = serde_json::to_string_pretty(&schema).unwrap() + "\n";
    if std::env::var_os("BIRDWATCH_BLESS").is_some() {
        std::fs::write(&path, &generated).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(committed == generated, "{} is out of date with the protocol's types; run the test with BIRDWATCH_BLESS=1", path.display());
}

/// Pins the schemas of both directions and of the session file.
#[test]
fn the_committed_schemas_match_the_types() {
    check("request.json", schema_for!(Request));
    check("response.json", schema_for!(Response));
    check("session.json", schema_for!(Session));
}
