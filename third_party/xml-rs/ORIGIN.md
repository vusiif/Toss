# xml-rs 0.8.29: audited Word-reader optimization

- Upstream: https://github.com/kornelski/xml-rs
- Release: https://crates.io/api/v1/crates/xml-rs/0.8.29/download
- Archive SHA256: e450f9b2ed1dff33c94c12589a87338689467b9c4f5d8a5710bd09a847d2c8a7
- License: MIT, original LICENSE retained. Complete published crate retained.
- User explicitly authorized this narrow local patch on 2026-10-27 as an exception to third_party/UPSTREAM.md. This is the already locked parser version, not a new parser dependency.

## Patch contract

Default features leave upstream event behavior unchanged. The opt-in feature `toss-omit-namespace-maps` emits an empty `XmlEvent::StartElement.namespace` snapshot. It still resolves element/attribute qualified names and namespace URIs, validates prefixes/declarations, checks matching closing tags, and parses text/entities normally. It is unsuitable for generic consumers that inspect the event namespace snapshot.

The only audited runtime consumer is docx-rs 0.4.18 through optional doxx/Word. Its reader discards the event namespace map; feature activation is an explicit dependency in doxx/Cargo.toml. Root and standalone probe patch tables pin this local crate. Do not enable this feature for another consumer without auditing its snapshot use, and re-audit when upgrading docx-rs/xml-rs.

Changes from the verified published crate: Cargo.toml adds the default-off feature; src/reader/parser.rs conditionally omits just `NamespaceStack::squash()` after QName resolution; src/lib.rs includes cfg(test) toss_tests; src/toss_tests.rs covers opt-in/default snapshots, namespace shadowing/default reset, resolved names/attributes, malformed prefixes/tags and Unicode/entities/CDATA. No upstream parsing limits/checks were disabled. Tests run with feature on and off.
