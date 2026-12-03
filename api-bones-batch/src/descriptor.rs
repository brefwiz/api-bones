// SPDX-License-Identifier: MIT
//! Declared batch method contracts from the generated file descriptor set.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use connectrpc::ConnectError;
use prost_reflect::{DescriptorPool, FieldDescriptor, Kind, MethodDescriptor};

pub(crate) type Methods = HashMap<String, String>;

/// Most `(descriptor content, service)` pairs the process retains: at most this
/// many results and descriptor copies, for the life of the process. A binary
/// has one pair per generated service it binds; a pair past the bound is decoded
/// on every call and not retained.
const MAX_CACHED_SERVICES: usize = 256;

static CACHE: Cache = Cache::new(MAX_CACHED_SERVICES);

type Discovered = Result<Arc<Methods>, ConnectError>;
type Slot = Arc<OnceLock<Discovered>>;

struct Entry {
    service: Box<str>,
    descriptor: Arc<[u8]>,
    slot: Slot,
}

/// Discovery results, refusals included, keyed by descriptor content and
/// service. The lock covers lookup and insertion only; a decode runs under its
/// own entry's slot, so only callers of that same pair wait for it.
struct Cache {
    entries: RwLock<Vec<Entry>>,
    capacity: usize,
}

impl Cache {
    const fn new(capacity: usize) -> Self {
        Self {
            entries: RwLock::new(Vec::new()),
            capacity,
        }
    }

    fn resolve(
        &self,
        descriptor: &[u8],
        service: &str,
        discover: impl FnOnce() -> Discovered,
    ) -> Discovered {
        match self.slot(descriptor, service) {
            Some(slot) => slot.get_or_init(discover).clone(),
            None => discover(),
        }
    }

    /// The pair's slot, reserved on first sight; `None` once the cache is full.
    fn slot(&self, descriptor: &[u8], service: &str) -> Option<Slot> {
        let found = find(
            &self.entries.read().unwrap_or_else(PoisonError::into_inner),
            descriptor,
            service,
        );
        if found.is_some() {
            return found;
        }
        let mut entries = self.entries.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = find(&entries, descriptor, service) {
            return Some(slot);
        }
        if entries.len() >= self.capacity {
            return None;
        }
        // The services of one descriptor set share one copy of it.
        let descriptor: Arc<[u8]> = entries
            .iter()
            .find(|entry| *entry.descriptor == *descriptor)
            .map_or_else(
                || Arc::from(descriptor),
                |entry| Arc::clone(&entry.descriptor),
            );
        let slot = Slot::default();
        entries.push(Entry {
            service: service.into(),
            descriptor,
            slot: Arc::clone(&slot),
        });
        Some(slot)
    }
}

fn find(entries: &[Entry], descriptor: &[u8], service: &str) -> Option<Slot> {
    entries
        .iter()
        .find(|entry| *entry.service == *service && *entry.descriptor == *descriptor)
        .map(|entry| Arc::clone(&entry.slot))
}

/// The batch relations `service` declares in `bytes`, decoded once per process
/// for each descriptor content and service.
pub(crate) fn batch_methods(bytes: &[u8], service: &str) -> Discovered {
    CACHE.resolve(bytes, service, || discover(bytes, service).map(Arc::new))
}

fn discover(bytes: &[u8], service: &str) -> Result<Methods, ConnectError> {
    let pool = DescriptorPool::decode(bytes).map_err(|error| {
        ConnectError::invalid_argument(format!("invalid batch client descriptor: {error}"))
    })?;
    let service = pool.get_service_by_name(service).ok_or_else(|| {
        ConnectError::invalid_argument("batch client service is missing from its descriptor")
    })?;
    let extension = pool
        .get_extension_by_name("bones.v1.batch_of")
        .ok_or_else(|| {
            ConnectError::invalid_argument("batch client descriptor has no batch policy discovery")
        })?;
    let mut methods = Methods::new();
    for method in service.methods() {
        let options = method.options();
        if !options.has_extension(&extension) {
            continue;
        }
        let relation = options.get_extension(&extension);
        let named = relation
            .as_str()
            .filter(|named| !named.is_empty())
            .ok_or_else(|| {
                ConnectError::invalid_argument(
                    "batch client descriptor has an empty batch relation",
                )
            })?;
        let single = match named.split_once('/') {
            Some((owner, single)) if owner == service.full_name() => single,
            Some(_) => {
                return Err(ConnectError::invalid_argument(
                    "batch relation names another service",
                ));
            }
            None => named,
        };
        if single == method.name()
            || !service
                .methods()
                .any(|candidate| candidate.name() == single)
        {
            return Err(ConnectError::invalid_argument(
                "batch relation must name a sibling single method",
            ));
        }
        let idempotency = options
            .get_field_by_name("idempotency_level")
            .and_then(|value| value.as_enum_number())
            .unwrap_or_default();
        if idempotency != 1 {
            return Err(ConnectError::invalid_argument(format!(
                "batch method {} must declare NO_SIDE_EFFECTS",
                method.name()
            )));
        }
        if method.is_client_streaming() || method.is_server_streaming() {
            return Err(ConnectError::invalid_argument("batch method must be unary"));
        }
        methods.insert(
            format!("{}/{}", service.full_name(), method.name()),
            format!("{}/{single}", service.full_name()),
        );
    }
    if methods.is_empty() && !service.methods().any(|method| is_unary_paging(&method)) {
        return Err(ConnectError::invalid_argument(
            "empty batch policy discovery",
        ));
    }
    Ok(methods)
}

fn carries(mut fields: impl Iterator<Item = FieldDescriptor>, message: &str) -> bool {
    fields.any(|field| matches!(field.kind(), Kind::Message(found) if found.full_name() == message))
}

/// A unary List the paged glue binds: the canonical paging shape of
/// `api_bones_automation::paging_policy` restricted to unary methods, i.e. a
/// `bones.v1.PageRequest` in, a `bones.v1.PageResponse` and exactly one
/// repeated field out.
fn is_unary_paging(method: &MethodDescriptor) -> bool {
    !method.is_client_streaming()
        && !method.is_server_streaming()
        && carries(method.input().fields(), "bones.v1.PageRequest")
        && carries(method.output().fields(), "bones.v1.PageResponse")
        && method
            .output()
            .fields()
            .filter(FieldDescriptor::is_list)
            .count()
            == 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use protox::file::{File, FileResolver, GoogleFileResolver};
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PATH: &str = "fixture/v1/fixture.proto";

    struct Resolver(String);

    impl FileResolver for Resolver {
        fn open_file(&self, name: &str) -> Result<File, protox::Error> {
            if name == PATH {
                return File::from_source(name, &self.0);
            }
            if let Some((_, bytes)) = api_bones_protos::files().find(|(path, _)| *path == name) {
                return File::from_source(name, std::str::from_utf8(bytes).expect("utf-8 proto"));
            }
            GoogleFileResolver::new().open_file(name)
        }
    }

    fn descriptor(imports: &str, services: &str) -> Vec<u8> {
        let source = format!(
            "syntax = \"proto3\"; package fixture.v1; {imports} \
             message Req {{ bones.v1.PageRequest page = 1; }} \
             message Res {{ repeated uint32 items = 1; bones.v1.PageResponse page = 2; }} \
             message Plain {{ string id = 1; }} \
             message Two {{ repeated uint32 a = 1; repeated uint32 b = 2; bones.v1.PageResponse page = 3; }} \
             {services}"
        );
        let mut compiler = protox::Compiler::with_file_resolver(Resolver(source));
        compiler.include_imports(true);
        compiler.open_file(PATH).expect("fixture compiles");
        compiler.encode_file_descriptor_set()
    }

    const IMPORTS: &str =
        "import \"bones/v1/annotations.proto\"; import \"bones/v1/pagination.proto\";";

    fn bind(services: &str) -> Discovered {
        batch_methods(&descriptor(IMPORTS, services), "fixture.v1.S")
    }

    fn refusal(result: Discovered) -> String {
        result
            .expect_err("discovery is refused")
            .message
            .unwrap_or_default()
    }

    #[test]
    fn a_list_only_service_binds_with_no_batch_methods() {
        let methods = bind("service S { rpc List(Req) returns (Res); }")
            .expect("paging methods need no batch sibling");
        assert!(methods.is_empty());
    }

    #[test]
    fn a_service_with_paging_and_batch_methods_keeps_its_relations() {
        let methods = bind(
            "service S { rpc List(Req) returns (Res) { option idempotency_level = NO_SIDE_EFFECTS; } \
             rpc BatchList(Plain) returns (Plain) { option idempotency_level = NO_SIDE_EFFECTS; option (bones.v1.batch_of) = \"List\"; } }",
        )
        .expect("batch relation is read");
        assert_eq!(methods.len(), 1);
        assert_eq!(
            methods.get("fixture.v1.S/BatchList").map(String::as_str),
            Some("fixture.v1.S/List")
        );
    }

    #[test]
    fn a_service_with_neither_batch_nor_paging_methods_is_refused() {
        let message = refusal(bind(
            "service S { rpc Get(Plain) returns (Plain); rpc Stream(Req) returns (stream Res); \
             rpc Upload(stream Req) returns (Res); rpc Mismatch(Plain) returns (Res); \
             rpc Ambiguous(Req) returns (Two); }",
        ));
        assert!(
            message.contains("empty batch policy discovery"),
            "{message}"
        );
    }

    #[test]
    fn a_service_without_methods_is_refused() {
        let message = refusal(bind("service S {}"));
        assert!(
            message.contains("empty batch policy discovery"),
            "{message}"
        );
    }

    #[test]
    fn a_descriptor_without_the_batch_extension_stays_refused() {
        let source = "syntax = \"proto3\"; package fixture.v1; \
             message Plain { string id = 1; } \
             service S { rpc Get(Plain) returns (Plain); }";
        let mut compiler = protox::Compiler::with_file_resolver(Resolver(source.to_owned()));
        compiler.include_imports(true);
        compiler.open_file(PATH).expect("fixture compiles");
        let bytes = compiler.encode_file_descriptor_set();
        let message = refusal(batch_methods(&bytes, "fixture.v1.S"));
        assert!(message.contains("no batch policy discovery"), "{message}");
    }

    #[test]
    fn paging_does_not_excuse_a_malformed_batch_relation() {
        let message = refusal(bind(
            "service S { rpc List(Req) returns (Res); \
             rpc BatchList(Plain) returns (Plain) { option idempotency_level = IDEMPOTENT; option (bones.v1.batch_of) = \"List\"; } }",
        ));
        assert!(
            message.contains("must declare NO_SIDE_EFFECTS"),
            "{message}"
        );
        let message = refusal(bind(
            "service S { rpc List(Req) returns (Res); \
             rpc BatchList(Plain) returns (Plain) { option idempotency_level = NO_SIDE_EFFECTS; option (bones.v1.batch_of) = \"Missing\"; } }",
        ));
        assert!(message.contains("sibling single method"), "{message}");
    }

    #[test]
    fn an_unknown_service_is_refused() {
        let bytes = descriptor(IMPORTS, "service S { rpc List(Req) returns (Res); }");
        let message = refusal(batch_methods(&bytes, "fixture.v1.Other"));
        assert!(message.contains("missing from its descriptor"), "{message}");
    }

    fn counted<'a>(
        cache: &'a Cache,
        decodes: &'a AtomicUsize,
    ) -> impl Fn(&[u8], &str) -> Discovered + 'a {
        move |bytes, service| {
            cache.resolve(bytes, service, || {
                decodes.fetch_add(1, Ordering::SeqCst);
                discover(bytes, service).map(Arc::new)
            })
        }
    }

    const BATCHED: &str = "service S { rpc List(Req) returns (Res) { option idempotency_level = NO_SIDE_EFFECTS; } \
         rpc BatchList(Plain) returns (Plain) { option idempotency_level = NO_SIDE_EFFECTS; option (bones.v1.batch_of) = \"List\"; } } \
         service T { rpc List(Req) returns (Res); }";

    #[test]
    fn equal_content_in_another_buffer_reuses_the_decode() {
        let bytes = descriptor(IMPORTS, BATCHED);
        let copy = bytes.clone();
        let (cache, decodes) = (Cache::new(8), AtomicUsize::new(0));
        let resolve = counted(&cache, &decodes);
        let first = resolve(&bytes, "fixture.v1.S").expect("discovered");
        let second = resolve(&copy, "fixture.v1.S").expect("discovered");
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(decodes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn another_service_or_other_content_is_decoded_apart() {
        let bytes = descriptor(IMPORTS, BATCHED);
        let other = descriptor(IMPORTS, "service S { rpc List(Req) returns (Res); }");
        let (cache, decodes) = (Cache::new(8), AtomicUsize::new(0));
        let resolve = counted(&cache, &decodes);
        assert_eq!(resolve(&bytes, "fixture.v1.S").expect("S").len(), 1);
        assert!(resolve(&bytes, "fixture.v1.T").expect("T").is_empty());
        assert!(resolve(&other, "fixture.v1.S").expect("other S").is_empty());
        assert_eq!(decodes.load(Ordering::SeqCst), 3);
        let entries = cache.entries.read().expect("unpoisoned");
        assert!(Arc::ptr_eq(&entries[0].descriptor, &entries[1].descriptor));
    }

    #[test]
    fn a_cached_refusal_is_identical_to_the_first_one() {
        let bytes = descriptor(IMPORTS, "service S {}");
        let (cache, decodes) = (Cache::new(8), AtomicUsize::new(0));
        let resolve = counted(&cache, &decodes);
        for (bytes, service) in [
            (bytes.as_slice(), "fixture.v1.S"),
            (bytes.as_slice(), "fixture.v1.Other"),
            (b"\xff".as_slice(), "fixture.v1.S"),
        ] {
            let uncached = discover(bytes, service).expect_err("refused");
            for _ in 0..2 {
                let cached = resolve(bytes, service).expect_err("refused");
                assert_eq!(cached.code, uncached.code);
                assert_eq!(cached.message, uncached.message);
            }
        }
        assert_eq!(decodes.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn concurrent_first_callers_share_one_decode() {
        let bytes = descriptor(IMPORTS, BATCHED);
        let (cache, decodes) = (Cache::new(8), AtomicUsize::new(0));
        let start = Barrier::new(8);
        let results: Vec<_> = std::thread::scope(|scope| {
            let callers: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        counted(&cache, &decodes)(&bytes, "fixture.v1.S").expect("discovered")
                    })
                })
                .collect();
            callers
                .into_iter()
                .map(|caller| caller.join().expect("caller finishes"))
                .collect()
        });
        assert!(results.iter().all(|found| Arc::ptr_eq(found, &results[0])));
        assert_eq!(decodes.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_decode_in_progress_does_not_block_another_pair() {
        let cache = Cache::new(8);
        let empty = || Ok(Arc::new(Methods::new()));
        cache
            .resolve(b"a", "slow", || {
                std::thread::scope(|scope| {
                    scope
                        .spawn(|| cache.resolve(b"a", "other", empty))
                        .join()
                        .expect("caller finishes")
                })
            })
            .expect("discovered");
    }

    #[test]
    fn a_full_cache_retains_nothing_more_and_still_answers() {
        let bytes = descriptor(IMPORTS, BATCHED);
        let (cache, decodes) = (Cache::new(1), AtomicUsize::new(0));
        let resolve = counted(&cache, &decodes);
        resolve(&bytes, "fixture.v1.S").expect("retained");
        for _ in 0..2 {
            assert!(
                resolve(&bytes, "fixture.v1.T")
                    .expect("answered")
                    .is_empty()
            );
        }
        resolve(&bytes, "fixture.v1.S").expect("still cached");
        assert_eq!(decodes.load(Ordering::SeqCst), 3);
        assert_eq!(cache.entries.read().expect("unpoisoned").len(), 1);
    }
}
