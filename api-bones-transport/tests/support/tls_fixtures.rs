// SPDX-License-Identifier: MIT
//! Certificates the `wasm32` suites state a client identity with.

use wasm_bindgen::JsValue;

/// Two CA certificates (public material, valid for a century) and a leaf of the
/// first naming `ok.peer.test`, as base64 DER.
pub const CA_A: &str = "-----BEGIN CERTIFICATE-----
MIIBeTCCAR6gAwIBAgIUD/XpWSU4rQPlV22J3CcIbOWTLvswCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOd2FzbS10ZXN0LWNhLWEwIBcNMjYxMTI4MTgxMjQ4WhgPMjEy
NjExMDQxODEyNDhaMBkxFzAVBgNVBAMMDndhc20tdGVzdC1jYS1hMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAELf0cPeTeeIszXZPp1bf0wzuXU2s4gOHokaH1rT7O
4tyheCX1TWpAUbf6Hd4+iXhUw/uadiMvI7mNYNAVcTAJcqNCMEAwHQYDVR0OBBYE
FPqaW3NZTpMM3pE+zqocH4+eq/OQMA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/
BAQDAgIEMAoGCCqGSM49BAMCA0kAMEYCIQDo9vxkkpgsunaJ3iELL5nNQAAT3+jq
c51jfxH3lHDqfQIhAM2EXlZWEZGSJ0MabAHKmuJRmQW/sSOe3+aGfhQ3+Bx+
-----END CERTIFICATE-----
";
pub const CA_B: &str = "-----BEGIN CERTIFICATE-----
MIIBeDCCAR6gAwIBAgIURpGfKavdUYwgTUoiMMgXFUnzDT8wCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOd2FzbS10ZXN0LWNhLWIwIBcNMjYxMTI4MTgxMjQ4WhgPMjEy
NjExMDQxODEyNDhaMBkxFzAVBgNVBAMMDndhc20tdGVzdC1jYS1iMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEw+DFUJo5D2WyTJho/v/dyzz/ojlIsvUD0sjLX7TH
aL8UwJ0q416jMOkT4OgOZEWR8/iYv4oIDFnfxUfHxSBeaqNCMEAwHQYDVR0OBBYE
FP4gVo2bcVUHRTpxy4OSNLg57kimMA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/
BAQDAgIEMAoGCCqGSM49BAMCA0gAMEUCIFxRYe5ykpv2A+2J+/uEDLiaHAmsjwG+
NSOgyZI6fIhcAiEAz9c2ud+tMOCz0Rj8BwpO4tPInjUuqg2SvP/TGlpbRYY=
-----END CERTIFICATE-----
";
pub const LEAF_OF_A: &str = "MIIBaDCCAQ2gAwIBAgIUOykHN02U/69o5RTIc2O6BfObM0EwCgYIKoZIzj0EAwIwGTEXMBUGA1UEAwwOd2FzbS10ZXN0LWNhLWEwIBcNMjYxMTI4MTgxMjQ4WhgPMjEyNjExMDQxODEyNDhaMA8xDTALBgNVBAMMBGxlYWYwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAASz3HiurrfAnOKGh4G0BbhvspznyiRa/1D4Grd4tobwNHa9vzao2nVsV7u2Ruwn1yScuvRp+5sWYBkImzwMLYfYozswOTAXBgNVHREEEDAOggxvay5wZWVyLnRlc3QwCQYDVR0TBAIwADATBgNVHSUEDDAKBggrBgEFBQcDATAKBggqhkjOPQQDAgNJADBGAiEAggIKM+3WG4PbSpySAe4UPoH3VqEb/8CHHfwtbbkrI1kCIQDxiwBJE8Cbrw4JTyFpXEWnu1JQu676llFhE7YX8BTVbw==";

/// A leaf, as base64 DER, whose one URI subjectAltName is
/// `spiffe://prod/ns/a/svc/b` and whose basicConstraints say `CA:FALSE`.
pub const LEAF_OF_B_ID: &str = "MIIBeTCCAR+gAwIBAgIUQy2xAarYtmamPp6dn9P+etC/QjgwCgYIKoZIzj0EAwIw\
IDEeMBwGA1UEAwwVd2FzbS10ZXN0LXNwaWZmZS1sZWFmMCAXDTI2MTIwMzE2MzEz\
M1oYDzIxMjYxMTA5MTYzMTMzWjAgMR4wHAYDVQQDDBV3YXNtLXRlc3Qtc3BpZmZl\
LWxlYWYwWTATBgcqhkjOPQIBBggqhkjOPQMBBwNCAAS/eCLsbgE4mMMXH1V1vngh\
9EXDSFP512X3qOGrkbB3S8LN/Yt0QBHJC/3xQzgbJcOyxdX1gzE4IAblflkciIaB\
ozUwMzAMBgNVHRMBAf8EAjAAMCMGA1UdEQQcMBqGGHNwaWZmZTovL3Byb2QvbnMv\
YS9zdmMvYjAKBggqhkjOPQQDAgNIADBFAiEAq+/Q0Gj7Dy+nKthsRtFZEyBtVVUJ\
DKGqG9oB/CCT04gCICva7Cnwi05O4NJw/0XtBUVC+Vf9913pnjm+TnyGQodz";

/// A client certificate and its key made for this run: a key pair of the
/// host's, written into the certificate given, whose one extended key usage
/// becomes client authentication. The signature no longer verifies, and the
/// core does not read it.
const CLIENT_PAIR: &str = r#"
const crypto = process.getBuiltinModule("node:crypto");
const der = Buffer.from(template, "base64");
const spkiOf = (key) => key.export({ type: "spki", format: "der" });
const held = spkiOf(new crypto.X509Certificate(der).publicKey);
const pair = crypto.generateKeyPairSync("ec", { namedCurve: "prime256v1" });
spkiOf(pair.publicKey).copy(der, der.indexOf(held));
const serverAuth = Buffer.from("06082b06010505070301", "hex");
const usage = der.indexOf(serverAuth);
if (usage >= 0) der[usage + serverAuth.length - 1] = 2;
const lines = der.toString("base64").match(/.{1,64}/g).join("\n");
return [
  `-----BEGIN CERTIFICATE-----\n${lines}\n-----END CERTIFICATE-----\n`,
  pair.privateKey.export({ type: "pkcs8", format: "pem" }),
];
"#;

/// A certificate chain and its key, both PEM, for a client `CA_A` stated.
pub fn client_pair() -> [String; 2] {
    client_pair_of(LEAF_OF_A)
}

/// [`client_pair`] written over `template`, a base64 DER certificate whose
/// names the pair keeps.
pub fn client_pair_of(template: &str) -> [String; 2] {
    let pair = js_sys::Function::new_with_args("template", CLIENT_PAIR)
        .call1(&JsValue::NULL, &JsValue::from_str(template))
        .expect("a key pair");
    [0, 1].map(|index| {
        js_sys::Array::from(&pair)
            .get(index)
            .as_string()
            .expect("PEM text")
    })
}
