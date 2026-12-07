// SPDX-License-Identifier: MIT
//! A stream borrows nothing of the object it came from.

use api_bones_sdk::Stream;
use api_bones_sdk_macros::client;

/// Stand-in for the module the proto build generates.
mod generated {
    pub mod contract {
        pub mod sdk {
            pub mod v1 {
                pub struct Tick;
            }
        }
    }
}

#[client(object)]
pub struct View;

#[client(object, surface = "s", proto = generated::contract::sdk::v1)]
impl View {
    #[export]
    pub async fn watch(&self, ticks: u32) -> Stream<generated::contract::sdk::v1::Tick> {
        std::future::pending().await
    }
}

async fn read_after_drop(view: View) {
    let stream = view.watch(2).await;
    drop(view);
    let _ = stream.next().await;
}

fn main() {
    drop(read_after_drop(View));
}

api_bones_sdk_macros::l2! { error_catalogs = &[] }
