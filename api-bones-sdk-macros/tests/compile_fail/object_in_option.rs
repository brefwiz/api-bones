// SPDX-License-Identifier: MIT
use api_bones_sdk::Error;
use api_bones_sdk_macros::client;

struct C;
struct ServerAnchor;

#[client(surface = "s")]
impl C {
    #[export]
    pub async fn f(&self) -> Result<Option<ServerAnchor>, Error> {
        std::future::pending().await
    }
}

fn main() {
    let _ = (C, ServerAnchor);
}

api_bones_sdk_macros::l2! { error_catalogs = &[] }
