Supplemental notices for locked Cargo packages

Each index entry matches a registry source and Cargo.lock checksum. Each
payload preserves the upstream bytes and is named by its SHA-256. Update
the index when a listed package changes.

The winapi GNU 0.4.0 target packages omit Cargo VCS metadata. The selected
upstream snapshot contains the same target package names, versions,
authors and license declarations. The two texts match the winapi 0.3.9
registry package. This identifies the notice source, not the exact source
revision used to publish the historical 0.4.0 target packages.

dispatch 0.2.0 declares MIT in its original Cargo manifest. Its recorded
revision supplies no separate license text. The candidate provenance and
local draft record this as an upstream license declaration.
