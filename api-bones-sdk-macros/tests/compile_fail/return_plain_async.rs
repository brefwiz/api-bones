// SPDX-License-Identifier: MIT
use api_bones_sdk_macros::client;

struct C;

#[client(surface = "s")]
impl C {
    #[export]
    pub async fn f(&self) -> String {
        std::future::pending().await
    }
}

fn main() {
    let _ = C;
}

api_bones_sdk_macros::l2! { error_catalogs = &[] }
