// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The steps of `../../../features/automation_resolvers.feature`.
//!
//! Every scenario compiles one contract against the shipped `bones/v1` files,
//! runs the declaration check `api-bones-automation` ships and reads the
//! resolver back through descriptor reflection.

use api_bones_automation::{CompileError, SurfaceInput, check_surface};
use cucumber::{given, then, when};
use prost_reflect::Value;

use super::shipped_resolver::{CONTRACT, compiler};
use crate::world::AutomationResolversWorld;

const SEARCH: &str = "contract.v1.Departures.FindDepartures";

const READ: &str = r#"kind: AUTHZ_KIND_AUTHENTICATED, requires: "departure:read""#;

const DEPARTURES: &str = r#"syntax = "proto3";
package contract.v1;
import "bones/v1/annotations.proto";
import "bones/v1/batch.proto";
import "google/protobuf/any.proto";

message Departure {
  string id = 1 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];
  int64 seats = 2 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];
}
message FindRequest { string query = 1; }
message FindResponse {
  repeated Departure departures = 1 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];
}
message GetDepartureRequest { string id = 1; }
message BatchGetDeparturesRequest { repeated string ids = 1; }
message DepartureResult {
  string id = 1;
  oneof outcome {
    Departure item = 2;
    bones.v1.ItemError error = 3;
  }
}
message BatchGetDeparturesResponse { repeated DepartureResult results = 1; }

service Departures {
  rpc FindDepartures({request}) returns (FindResponse) {
    option (bones.v1.authz) = { {read} };
    option (bones.v1.automation_action) = {
      label: { text: "Find departures" }
      effect: ACTION_EFFECT_PURE
      resolves: {
        query_field: "query"
        results_field: "departures"
        value_field: "{value}"
        label_field: "id"
        lookup_method: "{lookup}"
      }
    };
  }
  rpc GetDeparture(GetDepartureRequest) returns (Departure) {
    option (bones.v1.authz) = { {read} };
    option idempotency_level = NO_SIDE_EFFECTS;
  }
  rpc BatchGetDepartures(BatchGetDeparturesRequest) returns (BatchGetDeparturesResponse) {
    option (bones.v1.batch_of) = "GetDeparture";
    option (bones.v1.authz) = { {batch_authz} };
    {batch_level}
  }
}
"#;

/// What one scenario changes in the departures contract.
struct Declared {
    request: &'static str,
    value: &'static str,
    lookup: String,
    batch_authz: String,
    batch_level: &'static str,
}

impl Declared {
    fn looking_up(lookup: &str) -> Self {
        Self {
            request: "FindRequest",
            value: "id",
            lookup: lookup.to_owned(),
            batch_authz: READ.to_owned(),
            batch_level: "option idempotency_level = NO_SIDE_EFFECTS;",
        }
    }

    fn source(&self) -> String {
        DEPARTURES
            .replace("{request}", self.request)
            .replace("{value}", self.value)
            .replace("{lookup}", &self.lookup)
            .replace("{batch_authz}", &self.batch_authz)
            .replace("{batch_level}", self.batch_level)
            .replace("{read}", READ)
    }
}

#[given(expr = "a departure search whose saved values are looked up through {string}")]
fn given_lookup(world: &mut AutomationResolversWorld, lookup: String) {
    world.source = Declared::looking_up(&lookup).source();
}

#[given("a departure search that declares no lookup of saved values")]
fn given_no_lookup(world: &mut AutomationResolversWorld) {
    world.source = Declared::looking_up("").source();
}

#[given(regex = r"^a departure search whose lookup is declared with (.+)$")]
fn given_defect(world: &mut AutomationResolversWorld, defect: String) {
    let mut declared = Declared::looking_up("BatchGetDepartures");
    match defect.as_str() {
        "an RPC that is not a batch get" => declared.lookup = "GetDeparture".to_owned(),
        "a batch get that may have side effects" => declared.batch_level = "",
        "a batch get under another scope" => {
            declared.batch_authz = READ.replace("departure:read", "departure:audit");
        }
        "a batch get with a consumer permission" => {
            declared.batch_authz = format!(r#"{READ}, consumer_permission: "read""#);
        }
        "a batch get that admits another scope" => {
            declared.batch_authz = format!(r#"{READ}, admits: "departure:all""#);
        }
        "a batch get that admits a relayed person" => {
            declared.batch_authz = format!("{READ}, owner_relayed_person: true");
        }
        "a saved value that is not text" => declared.value = "seats",
        other => panic!("the contract names a defect this step cannot build: {other}"),
    }
    world.source = declared.source();
}

#[given("a departure search whose whole request is an untyped payload")]
fn given_untyped(world: &mut AutomationResolversWorld) {
    let mut declared = Declared::looking_up("BatchGetDepartures");
    declared.request = "google.protobuf.Any";
    world.source = declared.source();
}

#[when("the departure declarations are checked")]
fn when_checked(world: &mut AutomationResolversWorld) {
    let mut compiler = compiler(world.source.clone(), api_bones_protos::files());
    compiler.include_imports(true);
    compiler
        .open_file(CONTRACT)
        .unwrap_or_else(|e| panic!("contract failed to compile: {e}"));
    let set = compiler.encode_file_descriptor_set();
    let sources = [(CONTRACT.to_owned(), world.source.as_bytes().to_vec())];
    world.outcome = Some(check_surface(&SurfaceInput {
        descriptor_set: &set,
        sources: &sources,
    }));
    world.pool = Some(compiler.descriptor_pool());
}

#[then("the declarations are accepted with the departure search action")]
fn then_accepted(world: &mut AutomationResolversWorld) {
    let outcome = world.outcome.as_ref().expect("declarations not checked");
    let checked = outcome
        .as_ref()
        .unwrap_or_else(|e| panic!("the declarations were refused: {e}"));
    assert_eq!(checked.actions, [SEARCH]);
}

#[then(expr = "the compiled search looks saved values up through {string}")]
fn then_reads_lookup(world: &mut AutomationResolversWorld, lookup: String) {
    let pool = world.pool.as_ref().expect("contract not compiled");
    let extension = pool
        .get_extension_by_name("bones.v1.automation_action")
        .expect("the shipped vocabulary declares bones.v1.automation_action");
    let method = pool
        .get_service_by_name("contract.v1.Departures")
        .and_then(|service| service.methods().find(|m| m.name() == "FindDepartures"))
        .expect("the search method");
    let options = method.options();
    let action = options.get_extension(&extension);
    let Value::Message(action) = action.as_ref() else {
        panic!("automation_action is not a message");
    };
    let resolves = action
        .get_field_by_name("resolves")
        .expect("AutomationAction.resolves");
    let resolver = resolves.as_message().expect("resolves is a message");
    let declared = resolver
        .get_field_by_name("lookup_method")
        .expect("EntityResolver.lookup_method");
    assert_eq!(declared.as_str(), Some(lookup.as_str()));
}

#[then(expr = "the declarations are refused under rule {string} because {string}")]
fn then_refused(world: &mut AutomationResolversWorld, rule: String, reason: String) {
    let outcome = world.outcome.as_ref().expect("declarations not checked");
    let Err(CompileError::Refused(refusals)) = outcome else {
        panic!("the declarations must be refused: {outcome:?}");
    };
    assert!(
        refusals
            .iter()
            .any(|r| r.rule.as_str() == rule && r.detail.contains(&reason)),
        "no {rule} refusal says `{reason}`: {refusals:?}"
    );
}
