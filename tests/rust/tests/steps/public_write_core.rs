// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The Rust half of `tests/features/connect_public_write_core.feature`.

use api_bones::connect::UnsupportedPolicySchema;
use api_bones::connect::public_write::{
    PROOF_DETAIL_TYPE, index_public_write_policy, new_idempotency_key, now_unix,
};
use api_bones_connect_l2::public_write::{public_write_proof, public_write_proof_demand};
use cucumber::{given, then, when};

use crate::world::PublicWriteCoreWorld as World;

/// A protobuf message under construction. Zero and empty values are omitted.
#[derive(Default)]
struct Message(Vec<u8>);

impl Message {
    fn varint(&mut self, mut number: u64) {
        while number >= 0x80 {
            self.0
                .push(u8::try_from(number & 0x7f).expect("seven bits") | 0x80);
            number >>= 7;
        }
        self.0.push(u8::try_from(number).expect("seven bits"));
    }

    fn bytes(mut self, field: u64, value: &[u8]) -> Self {
        if !value.is_empty() {
            self.varint(field << 3 | 2);
            self.varint(value.len() as u64);
            self.0.extend_from_slice(value);
        }
        self
    }

    fn number(mut self, field: u64, value: u64) -> Self {
        if value != 0 {
            self.varint(field << 3);
            self.varint(value);
        }
        self
    }

    /// The argument type of the export it is passed to.
    fn read<T: buffa::Message>(&self) -> T {
        T::decode_from_slice(&self.0).expect("the step encodes the export's argument")
    }
}

/// The header the Layer 2 export answers for the given submission.
fn header(world: &World, bits: u32, now: u64) -> String {
    let input = Message::default()
        .bytes(1, world.rpc.as_bytes())
        .bytes(2, world.organization.as_bytes())
        .bytes(3, world.idempotency_key.as_bytes())
        .number(4, u64::from(bits))
        .number(5, now);
    public_write_proof(&input.read()).header
}

#[given(expr = "a public write to {string} for organization {string} with key {string}")]
fn submission(world: &mut World, rpc: String, organization: String, key: String) {
    world.rpc = rpc;
    world.organization = organization;
    world.idempotency_key = key;
}

#[when(expr = "the core proves it with {int} bits at unix time {int}")]
fn prove(world: &mut World, bits: u32, now: u64) {
    world.header = Some(header(world, bits, now));
}

#[when(expr = "the core proves it with {int} bits and no time")]
fn prove_now(world: &mut World, bits: u32) {
    let before = now_unix();
    world.header = Some(header(world, bits, 0));
    world.clock = (before, now_unix());
}

#[then("there is no proof header")]
fn no_header(world: &mut World) {
    assert_eq!(world.header.as_deref(), Some(""));
}

#[then(expr = "the proof header names the current bucket of {int} seconds")]
fn current_bucket(world: &mut World, seconds: u64) {
    let header = world.header.as_deref().expect("a proof ran");
    let bucket: u64 = header
        .split('.')
        .nth(1)
        .and_then(|bucket| bucket.parse().ok())
        .expect("the header names a bucket");
    let (before, after) = world.clock;
    assert!(
        (before / seconds..=after / seconds).contains(&bucket),
        "{header}"
    );
}

#[then(expr = "the proof header is {string}")]
fn header_is(world: &mut World, expected: String) {
    assert_eq!(world.header.as_deref(), Some(expected.as_str()));
}

#[given(expr = "a refusal detail of bytes {string}")]
fn detail(world: &mut World, hex: String) {
    refusal(
        world,
        "failed_precondition".to_owned(),
        PROOF_DETAIL_TYPE.to_owned(),
        hex,
    );
}

#[given(expr = "a refusal with code {string} and a detail of type {string} of bytes {string}")]
fn refusal(world: &mut World, code: String, kind: String, hex: String) {
    world.connect_code = code;
    world.detail_type = kind;
    world.detail = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).expect("the contract writes ASCII hex");
            u8::from_str_radix(pair, 16).expect("the contract writes hex")
        })
        .collect();
}

#[when("the core reads the proof demand")]
fn read_demand(world: &mut World) {
    let detail = Message::default()
        .bytes(1, world.connect_code.as_bytes())
        .bytes(2, world.detail_type.as_bytes())
        .bytes(3, &world.detail);
    let answer = public_write_proof_demand(&detail.read());
    world.demand = Some(
        answer
            .required
            .then_some((answer.difficulty_bits, answer.server_time_unix)),
    );
}

#[then(expr = "the demand is {int} bits at unix time {int}")]
fn demand_is(world: &mut World, bits: u32, at: u64) {
    assert_eq!(world.demand, Some(Some((bits, at))));
}

#[then("there is no proof demand")]
fn no_demand(world: &mut World) {
    assert_eq!(world.demand, Some(None));
}

#[given("the core minted an idempotency key")]
fn minted(world: &mut World) {
    world.keys = vec![new_idempotency_key().expect("the host has a random source")];
}

#[when("the core mints another idempotency key")]
fn mint_another(world: &mut World) {
    world
        .keys
        .push(new_idempotency_key().expect("the host has a random source"));
}

#[then(expr = "each key is {int} URL-safe characters")]
fn key_shape(world: &mut World, length: usize) {
    for key in &world.keys {
        assert_eq!(key.len(), length, "{key}");
        assert!(
            key.bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
            "{key}"
        );
    }
}

#[then("the two keys differ")]
fn keys_differ(world: &mut World) {
    assert_eq!(world.keys.len(), 2);
    assert_ne!(world.keys[0], world.keys[1]);
}

const BOOK: &str = "/x.v1.Public/Book";

fn field(json_name: &str, number: u32) -> serde_json::Value {
    serde_json::json!({"name": json_name, "jsonName": json_name, "number": number})
}

#[given(
    expr = "a method policy declaring a {string} public write with organization field {string} and idempotency key field {string}"
)]
fn declaring(world: &mut World, kind: String, organization: String, key: String) {
    let mut declared = serde_json::json!({"kind": kind, "orgField": field(&organization, 1)});
    if !key.is_empty() {
        declared["idempotencyKeyField"] = field(&key, 2);
    }
    world.policy_methods =
        vec![serde_json::json!({"rpc": BOOK, "procedure": "unary", "publicWrite": declared})];
}

#[given(expr = "the declaration names {int} bits of work")]
fn naming_bits(world: &mut World, bits: u32) {
    world.policy_methods[0]["publicWrite"]["difficultyBits"] = bits.into();
}

#[given("the policy also declares a trusted public write")]
fn beside_trusted(world: &mut World) {
    world.policy_methods.push(serde_json::json!({
        "rpc": "/x.v1.Public/Join",
        "procedure": "unary",
        "publicWrite": {
            "kind": "SIGNAL",
            "orgField": field("orgId", 1),
            "idempotencyKeyField": field("requestKey", 2),
        },
    }));
}

#[given(expr = "a method policy at schema version {int}")]
fn at_schema(world: &mut World, version: u64) {
    world.policy_schema = Some(version);
}

#[when("the core reads the public write policy")]
fn read_policy(world: &mut World) {
    let document = serde_json::json!({
        "schemaVersion": world.policy_schema.unwrap_or(3),
        "methods": world.policy_methods,
    });
    let answer = index_public_write_policy(&document.to_string());
    world.indexed = answer.as_ref().ok().cloned();
    world.schema_refusal = answer.err();
}

#[then(expr = "the method needs {int} bits of work")]
fn needs_bits(world: &mut World, bits: u32) {
    let method = &world.indexed.as_ref().expect("the policy was indexed")[BOOK];
    assert_eq!(method.difficulty_bits(), bits);
}

#[then(expr = "the method's organization field is {string}")]
fn organization_field(world: &mut World, name: String) {
    let method = &world.indexed.as_ref().expect("the policy was indexed")[BOOK];
    assert_eq!(method.organization_json_name(), name);
}

#[then(expr = "the method's idempotency key field is {string}")]
fn key_field(world: &mut World, name: String) {
    let method = &world.indexed.as_ref().expect("the policy was indexed")[BOOK];
    let declared = Some(name.as_str()).filter(|name| !name.is_empty());
    assert_eq!(method.idempotency_key_json_name(), declared);
}

#[then("the policy grants no method")]
fn grants_nothing(world: &mut World) {
    let methods = world.indexed.as_ref().expect("the policy was indexed");
    assert!(methods.is_empty(), "{methods:?}");
}

#[then("the policy is refused for an unsupported schema")]
fn policy_refused(world: &mut World) {
    let found = "999".to_owned();
    assert_eq!(
        world.schema_refusal,
        Some(UnsupportedPolicySchema { found })
    );
}
