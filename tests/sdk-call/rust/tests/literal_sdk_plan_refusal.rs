// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_plan_refusal.feature` through the literal Rust steps.
//! With `SDK_LANE=typescript` the TypeScript wrapper refuses.

#[path = "support/surface.rs"]
mod surface;
#[path = "world.rs"]
mod world;

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_plan_refusal.feature"
    );
    surface::run("sdk-plan-refusal", features).await;
}
