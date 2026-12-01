// SPDX-License-Identifier: MIT
use api_bones_sdk::Error;
use api_bones_sdk_macros::client;

struct C;
struct Unmarked;

#[client(surface = "s")]
impl C {
    #[export]
    pub async fn f(&self) -> Result<Unmarked, Error> {
        std::future::pending().await
    }
}

fn main() {
    let _ = (C, Unmarked);
}

api_bones_sdk_macros::l2! { error_catalogs = &[] }
