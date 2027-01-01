// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Runs `../features/sdk_object.feature` through the literal Rust steps. With
//! `SDK_LANE=typescript` the views are the TypeScript wrapper's, which a
//! caller's drop has the lane free.

#[path = "support/surface.rs"]
mod surface;
#[path = "world.rs"]
mod world;

#[tokio::main]
async fn main() {
    let features = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../features/sdk_object.feature"
    );
    // Held to the surface that owns the file: every export of it must be
    // called.
    surface::run("sdk-object", features).await;
}
