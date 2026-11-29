// SPDX-License-Identifier: LicenseRef-Brefwiz-Proprietary
//! Every committed golden of the `sdk_call` feature, replayed through both
//! backends against the real fixture: the run and the close are green and each
//! step's outcome equals the recorded one.

use std::path::PathBuf;

use crate::common::{Kind, on_big_stack, program, run};
use api_bones_sdk_testkit::golden::{self, Golden};
use serde_json::json;

const CHUNKS: usize = 6;

fn goldens() -> Vec<(String, Golden)> {
    let directory = PathBuf::from(format!(
        "{}/../tests/sdk-call/golden/sdk_call",
        env!("CARGO_MANIFEST_DIR")
    ));
    let mut files: Vec<PathBuf> = std::fs::read_dir(&directory)
        .expect("the golden directory reads")
        .map(|entry| entry.expect("the entry reads").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|file| {
            let text = std::fs::read_to_string(&file).expect("the golden reads");
            let want = serde_json::from_str(&text).expect("the golden parses");
            let slug = file
                .file_stem()
                .expect("the golden has a name")
                .to_string_lossy()
                .into_owned();
            (slug, want)
        })
        .collect()
}

async fn replay(kind: Kind, slug: &str, want: &Golden) {
    let scenario = program(json!({
        "slug": slug,
        "title": want.title,
        "line": want.line,
        "steps": want.steps.iter().map(|step| json!({
            "text": step.text,
            "kind": step.kind,
            "ops": step.ops,
        })).collect::<Vec<_>>(),
    }));
    let ran = run(kind, &scenario).await;
    let got = ran
        .run
        .unwrap_or_else(|failure| panic!("{slug} ({kind:?}): {failure:?}"));
    ran.closed
        .unwrap_or_else(|error| panic!("{slug} ({kind:?}) did not close: {error}"));
    assert_eq!(got.steps.len(), want.steps.len(), "{slug} ({kind:?})");
    for (want_step, got_step) in want.steps.iter().zip(&got.steps) {
        let expected = golden::expanded(&want_step.outcome).expect("the golden expands");
        assert_eq!(
            expected, got_step.outcome,
            "{slug} ({kind:?}) step `{}`",
            want_step.text
        );
    }
}

fn replay_chunk(kind: Kind, chunk: usize) {
    let all = goldens();
    assert_eq!(all.len(), 90, "the corpus holds 90 goldens");
    let size = all.len() / CHUNKS;
    let mine: Vec<_> = all.into_iter().skip(chunk * size).take(size).collect();
    on_big_stack(move || async move {
        for (slug, want) in &mine {
            replay(kind, slug, want).await;
        }
    });
}

macro_rules! chunks {
    ($($name:ident: $kind:expr, $chunk:expr;)*) => {
        $(
            #[test]
            fn $name() {
                replay_chunk($kind, $chunk);
            }
        )*
    };
}

chunks! {
    direct_goldens_0: Kind::Direct, 0;
    direct_goldens_1: Kind::Direct, 1;
    direct_goldens_2: Kind::Direct, 2;
    direct_goldens_3: Kind::Direct, 3;
    direct_goldens_4: Kind::Direct, 4;
    direct_goldens_5: Kind::Direct, 5;
    ffi_goldens_0: Kind::Ffi, 0;
    ffi_goldens_1: Kind::Ffi, 1;
    ffi_goldens_2: Kind::Ffi, 2;
    ffi_goldens_3: Kind::Ffi, 3;
    ffi_goldens_4: Kind::Ffi, 4;
    ffi_goldens_5: Kind::Ffi, 5;
}
