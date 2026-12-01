// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! The rows of the fleet identity surface: an SDK opened at a host of the
//! fleet, a host with no workload identity, and a refusal stamped by an
//! emitter. No row names a language; the lane renders the refusal through the
//! members file.

use super::Row;
use crate::compile::{CompileError, Regs};
use crate::program::{Base, ErrorExpect, FLEET_HTTP, FLEET_HTTPS, Kind, Op};

/// The base address a step names, which is one of the two the program knows.
fn fleet_base(address: &str) -> Result<Base, CompileError> {
    match address {
        FLEET_HTTP => Ok(Base::FleetHttp),
        FLEET_HTTPS => Ok(Base::FleetHttps),
        other => Err(CompileError::Build(format!(
            "`{other}` is not an address the program knows: `{FLEET_HTTP}` or `{FLEET_HTTPS}`"
        ))),
    }
}

/// The rows of the fleet identity surface.
pub(super) fn fleet_rows() -> Vec<Row> {
    vec![
        Row {
            pattern: "the SDK is opened at {string}",
            kind: Kind::Sdk,
            build: |c, r| {
                let base = fleet_base(&c.s(0))?;
                let id = r.fresh();
                r.sdk = Some(id.clone());
                r.opened = Some(id.clone());
                r.last = Some(id.clone());
                Ok(vec![Op::Open {
                    id,
                    base,
                    default_page_size: r.default_page_size,
                }])
            },
        },
        Row {
            pattern: "the host has no workload identity",
            kind: Kind::Host,
            build: |_, _| Ok(vec![Op::FleetBare]),
        },
        Row {
            pattern: "the call is refused by the emitter {string} as {string} with the platform code {string}",
            kind: Kind::Sdk,
            build: |c, r| {
                Ok(vec![Op::ExpectError {
                    of: Regs::need(&r.last, "a call that can be refused")?,
                    check: ErrorExpect {
                        emitter: Some(c.s(0)),
                        connect: Some(c.s(1)),
                        platform: Some(c.s(2)),
                        ..ErrorExpect::default()
                    },
                }])
            },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::{Captures, Pattern};

    fn row(pattern: &str) -> Row {
        *fleet_rows()
            .iter()
            .find(|row| row.pattern == pattern)
            .expect("the row exists")
    }

    fn lower(pattern: &str, text: &str, regs: &mut Regs) -> Result<Vec<Op>, CompileError> {
        let row = row(pattern);
        let captures: Captures = Pattern::new(row.pattern)
            .expect("a cucumber expression")
            .captures(text)
            .expect("the step text matches");
        (row.build)(&captures, regs)
    }

    #[test]
    fn opening_at_each_fleet_address_names_its_base_and_registers_the_sdk() {
        for (address, base) in [
            (FLEET_HTTP, Base::FleetHttp),
            (FLEET_HTTPS, Base::FleetHttps),
        ] {
            let mut regs = Regs::default();
            let ops = lower(
                "the SDK is opened at {string}",
                &format!("the SDK is opened at \"{address}\""),
                &mut regs,
            )
            .expect("an address of the program");
            let [Op::Open { id, base: got, .. }] = ops.as_slice() else {
                panic!("one open op, got {ops:?}");
            };
            assert_eq!(*got, base);
            assert_eq!(regs.sdk.as_ref(), Some(id));
            assert_eq!(regs.opened.as_ref(), Some(id));
            assert_eq!(regs.last.as_ref(), Some(id));
        }
    }

    #[test]
    fn an_address_the_program_does_not_know_is_refused() {
        let error = lower(
            "the SDK is opened at {string}",
            "the SDK is opened at \"http://example.org\"",
            &mut Regs::default(),
        )
        .expect_err("not an address of the program");
        assert!(error.to_string().contains("http://example.org"));
    }

    #[test]
    fn a_host_with_no_workload_identity_is_the_bare_fleet_op() {
        let ops = lower(
            "the host has no workload identity",
            "the host has no workload identity",
            &mut Regs::default(),
        )
        .expect("no capture");
        assert_eq!(ops, vec![Op::FleetBare]);
    }

    #[test]
    fn a_refusal_by_an_emitter_judges_emitter_connect_and_platform() {
        let mut regs = Regs {
            last: Some("o2".into()),
            ..Regs::default()
        };
        let ops = lower(
            "the call is refused by the emitter {string} as {string} with the platform code {string}",
            "the call is refused by the emitter \"bones\" as \"unavailable\" with the platform code \"SERVICE_UNAVAILABLE\"",
            &mut regs,
        )
        .expect("a refused call");
        let [Op::ExpectError { of, check }] = ops.as_slice() else {
            panic!("one expect.error op, got {ops:?}");
        };
        assert_eq!(of, "o2");
        assert_eq!(check.emitter.as_deref(), Some("bones"));
        assert_eq!(check.connect.as_deref(), Some("unavailable"));
        assert_eq!(check.platform.as_deref(), Some("SERVICE_UNAVAILABLE"));
        assert_eq!(check.code, None);
    }

    #[test]
    fn a_refusal_with_no_call_before_it_is_refused() {
        let error = lower(
            "the call is refused by the emitter {string} as {string} with the platform code {string}",
            "the call is refused by the emitter \"bones\" as \"unavailable\" with the platform code \"X\"",
            &mut Regs::default(),
        )
        .expect_err("no call before");
        assert!(error.to_string().contains("no earlier step"));
    }
}
