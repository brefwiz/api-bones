// SPDX-License-Identifier: MIT
//! A contract whose one read is marked as a subject check, shared by the
//! compiler tests and the BDD lane.

pub const CHECKED: &str = r#"
syntax = "proto3";
package orders.v1;
import "bones/v1/annotations.proto";
import "bones/v1/pagination.proto";
import "bones/v1/subject_check.proto";
import "google/api/field_behavior.proto";

message GetOrderRequest {
  string order_id = 1;
  string list_id = 2;
  optional string view = 3;
}
message GetOrderResponse { string id = 1; }

service Orders {
  rpc GetOrder(GetOrderRequest) returns (GetOrderResponse) {
    option idempotency_level = NO_SIDE_EFFECTS;
    option (bones.v1.errors) = "NOT_FOUND";
    option (bones.v1.authz) = { kind: AUTHZ_KIND_AUTHENTICATED, requires: "orders:read" };
    option (bones.v1.subject_check) = {
      subject: { kind: "order", field: "order_id" }
      within: { kind: "order_list", field: "list_id" }
    };
  }
}
"#;
