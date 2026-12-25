// SPDX-License-Identifier: MIT
//! The orders contract with one automation template, which each lane that
//! compiles a release mutates into its own cases.

pub const ORDERS_CONTRACT: &str = r#"
syntax = "proto3";
package orders.v1;
import "bones/v1/annotations.proto";
import "bones/v1/automation_manifest.proto";

message OrderPlaced {
  option (bones.v1.automation_trigger) = { label: { text: "Order placed" } };
  string order_id = 1 [(bones.v1.classification) = DATA_CLASSIFICATION_INTERNAL];
}
message ShipRequest { string order_id = 1; }
message ShipResponse { string shipment_id = 1; }

service Orders {
  option (bones.v1.automation_templates) = {
    name: "ship-on-order"
    label: { text: "Ship on order" }
    document: {
      trigger: { event: "orders.v1.OrderPlaced" }
      steps: {
        id: "ship"
        action: {
          action: { method: "orders.v1.Orders.Ship" }
          inputs: { field: "order_id" trigger_field: "order_id" }
        }
      }
    }
  };
  rpc Ship(ShipRequest) returns (ShipResponse) {
    option (bones.v1.authz) = { kind: AUTHZ_KIND_AUTHENTICATED, requires: "orders:ship" };
    option (bones.v1.automation_action) = {
      label: { text: "Ship an order" }
      effect: ACTION_EFFECT_COMPENSABLE
      idempotency: IDEMPOTENCY_MODE_NATURAL
    };
  }
}
"#;
