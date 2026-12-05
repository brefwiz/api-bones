// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! A process that only unclaims, through the test service's widgets client,
//! from claims that cannot answer and hold the secret named by
//! `API_BONES_UNCLAIM_PROBE`. The `sdk_host_interface` target runs it and reads
//! everything it writes.

use std::sync::Arc;

use api_bones_sdk::call::CallEnv;
use api_bones_sdk::{HostUnavailable, SpanEnd, SpanSink, SpanStart, SpanStarted, Tracer};
use api_bones_test_service_l2::{WidgetClaims, WidgetsClient};

/// Claims that cannot answer an unclaim, holding the secret they fail with.
#[derive(Debug)]
struct Claims {
    secret: String,
}

impl WidgetClaims for Claims {
    fn claim(&self, _widget_id: &str, _at_unix: i64) -> bool {
        false
    }

    fn unclaim(&self, _widget_id: &str) -> Result<bool, HostUnavailable> {
        Err::<bool, _>(self.secret.clone()).map_err(|_secret| HostUnavailable)
    }
}

/// A sink that records every span, so the core reports them as it does in the
/// scenario.
#[derive(Debug)]
struct Recording;

impl SpanSink for Recording {
    fn start(&self, _span: &SpanStart) -> SpanStarted {
        SpanStarted {
            traceparent: String::new(),
            recording: true,
        }
    }

    fn end(&self, _span: &SpanEnd) {}
}

#[tokio::main]
async fn main() {
    let secret = std::env::var("API_BONES_UNCLAIM_PROBE").expect("the secret to hold");
    let env = CallEnv::anonymous().with_tracer(Tracer::new(Arc::new(Recording)));
    let widgets = WidgetsClient::new("http://localhost:8080", env).expect("the client opens");
    let refused = widgets.unclaim_widget(&Claims { secret }, "w1".to_owned());
    assert!(refused.is_err(), "the probe is refused");
}
