// SPDX-License-Identifier: MIT
use api_bones_sdk_macros::client;

#[client(object)]
pub struct View;

#[client(object, surface = "s")]
impl View {
    #[export]
    pub async fn reload(&self) -> Result<(), api_bones_sdk::Error> {
        std::future::pending().await
    }
}

async fn reload_and_drop(view: View) {
    let pending = view.reload();
    drop(view);
    let _ = pending.await;
}

fn main() {
    drop(reload_and_drop(View));
}

api_bones_sdk_macros::l2! { error_catalogs = &[] }
