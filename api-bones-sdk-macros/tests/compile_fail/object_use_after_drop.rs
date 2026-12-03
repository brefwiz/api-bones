// SPDX-License-Identifier: MIT
use api_bones_sdk_macros::client;

#[client(object)]
pub struct View;

#[client(object, surface = "s")]
impl View {
    #[export(sync)]
    pub fn name(&self) -> String {
        String::new()
    }
}

fn main() {
    let view = View;
    drop(view);
    let _ = view.name();
}

api_bones_sdk_macros::l2! { error_catalogs = &[] }
