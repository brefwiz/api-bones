// SPDX-License-Identifier: MIT
//! A crate with a `#[client]` and no `l2!` does not compile: the `#[export]`
//! expansion names `crate::__api_bones_l2_register`.

use api_bones_sdk_macros::client;

pub struct Numbers;

#[client(surface = "numbers")]
impl Numbers {
    #[export(sync)]
    pub fn one(&self) -> u32 {
        1
    }
}

fn main() {}
